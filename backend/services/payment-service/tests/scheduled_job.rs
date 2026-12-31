mod support;

use std::time::Duration;

use axum::http::StatusCode;
use jaypay_common::{
    jobs::{self, Admitted, Asked, Change, Definition, Every, Job, StartedBy, State},
    metrics::Metrics,
    staff::StaffReason,
};
use payment_service::{
    adapter::ledger_pass::{CHECKED, JOB, Pass, PassGauges, PassTiming, Phase, Stepped},
    domain::debit_request_id,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{
    faults::Gate,
    passes::{AT_ONCE, Stack, Worker, count, counts, gauge, moved},
};
use time::OffsetDateTime;
use uuid::Uuid;

const A_STEP_READS: i64 = 200;
const A_PAGE: i64 = 1_000;
const AN_HOUR: i32 = 60 * 60;
const A_DAY: i32 = 24 * AN_HOUR;
const ON_THE_HOUR: i64 = 1_800_000_000;
const NONE: [i64; 0] = [];
const NOTHING_MORE: [Vec<String>; 0] = [];
const PAGES_FAIL_BEFORE_THE_LEDGER_IS_ASKED_ABOUT_PAYMENTS: usize = 7;

fn reason() -> StaffReason {
    StaffReason {
        code: "SYSTEM_FAULT",
        note: "the ledger is restored tonight".to_owned(),
        reference: Some("OPS-1038".to_owned()),
        staff: "operator-kim".to_owned(),
    }
}

async fn in_the_database(stack: &Stack, after: &str) -> OffsetDateTime {
    sqlx::query_scalar("SELECT clock_timestamp() + $1::text::interval")
        .bind(after)
        .fetch_one(stack.pool())
        .await
        .unwrap()
}

async fn paused_for(stack: &Stack, worker: &Worker, long: &str) -> Change {
    let until = in_the_database(stack, long).await;
    let (request_key, reason) = (Uuid::now_v7().to_string(), reason());
    let asked = Asked {
        request_key: &request_key,
        reason: &reason,
    };
    jobs::pause(stack.pool(), &**worker, asked, until)
        .await
        .unwrap()
        .unwrap()
}

async fn paused(stack: &Stack, worker: &Worker) -> Change {
    paused_for(stack, worker, "1 hour").await
}

async fn looked(stack: &Stack, worker: &Worker) -> Admitted {
    jobs::look(stack.pool(), &**worker).await.unwrap()
}

async fn the_pause_is_over(stack: &Stack) {
    let over = sqlx::query(
        "UPDATE scheduled_job SET paused_until = clock_timestamp() - interval '1 second' WHERE job_name = $1",
    )
    .bind(JOB)
    .execute(stack.pool())
    .await
    .unwrap();
    assert_eq!(over.rows_affected(), 1);
}

async fn a_day_of_the_pause_goes_by(stack: &Stack) {
    stack.the_last_pass_was(A_DAY).await;
    let nearer = sqlx::query(
        "UPDATE scheduled_job SET paused_until = paused_until - interval '1 day' WHERE job_name = $1",
    )
    .bind(JOB)
    .execute(stack.pool())
    .await
    .unwrap();
    assert_eq!(nearer.rows_affected(), 1);
}

async fn settled_on_the_next_payout_day_of_the_pause(stack: &Stack) {
    let before = in_the_database(stack, "0").await;
    stack.beside.service.settle().await;
    let as_long = sqlx::query(
        "UPDATE scheduled_job SET paused_until = paused_until + (clock_timestamp() - $2) \
         WHERE job_name = $1",
    )
    .bind(JOB)
    .bind(before)
    .execute(stack.pool())
    .await
    .unwrap();
    assert_eq!(as_long.rows_affected(), 1);
}

async fn waiting_for_their_payout(stack: &Stack) -> Vec<i64> {
    sqlx::query_scalar("SELECT payment_id FROM payment_ledger_late_payout ORDER BY payment_id")
        .fetch_all(stack.pool())
        .await
        .unwrap()
}

async fn findings_as_they_are_kept(stack: &Stack) -> Value {
    stack.everything_kept().await[1].clone()
}

async fn ended_by_a_step(worker: &Worker, pass: &Pass) {
    let stepped = worker.step(pass).await.unwrap();
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
}

async fn ended_after_the_step_it_was_in(worker: &Worker, pass: &Pass) {
    let in_flight = moved(worker.step(pass).await.unwrap());
    ended_by_a_step(worker, &in_flight).await;
}

fn stopped_by(pass: &Value, pause: &Change) {
    assert_eq!(pass["phase"], "ENDED", "{pass}");
    assert_eq!(pass["result"], "INCOMPLETE", "{pass}");
    assert_eq!(pass["gave_up"], true, "{pass}");
    assert_eq!(
        pass["stop_asked_by_change"],
        json!(pause.change_id),
        "{pass}"
    );
    assert_eq!(pass["lease_id"], Value::Null, "{pass}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_check_of_the_payments_begins_once_an_hour_at_half_past_the_hour() {
    let stack = Stack::start().await;
    let worker = stack.timed("a", PassTiming::default());
    let definition = worker.definition();
    let at = |seconds: i64, micros: i64| {
        OffsetDateTime::from_unix_timestamp(seconds).unwrap() + time::Duration::microseconds(micros)
    };

    assert_eq!(
        definition,
        Definition {
            name: "check-payments-against-the-ledger",
            schedule: Every {
                period: Duration::from_secs(60 * 60),
                offset: Duration::from_secs(30 * 60),
            },
        }
    );
    assert_eq!(JOB, definition.name);
    assert_eq!(
        definition.schedule.slot_of(at(ON_THE_HOUR + 1_800, -1)),
        at(ON_THE_HOUR - 1_800, 0)
    );
    assert_eq!(
        definition.schedule.slot_of(at(ON_THE_HOUR + 1_800, 0)),
        at(ON_THE_HOUR + 1_800, 0)
    );

    assert_eq!(
        jobs::admit(stack.pool(), &*worker).await.unwrap(),
        Admitted::Began(StartedBy::Timer)
    );
    let first = stack.ended_as_it_is(&worker).await;
    assert_eq!(first["started_by"], "TIMER");
    assert_eq!(first["asked_by_change"], Value::Null);
    let read_its_ceiling_after_it_started: bool = sqlx::query_scalar(
        "SELECT ceiling_read_at > started_at AND ceiling_read_at <= ended_at FROM payment_ledger_pass",
    )
    .fetch_one(stack.pool())
    .await
    .unwrap();
    assert!(read_its_ceiling_after_it_started, "{first}");
    let slot = definition
        .schedule
        .slot_of(in_the_database(&stack, "0").await);
    let started_at = async |at: OffsetDateTime| {
        sqlx::query("UPDATE payment_ledger_pass SET started_at = $1")
            .bind(at)
            .execute(stack.pool())
            .await
            .unwrap();
    };

    started_at(slot + time::Duration::HOUR).await;
    assert_eq!(looked(&stack, &worker).await, Admitted::Rests);
    assert_eq!(stack.passes().await, 1);

    started_at(slot - time::Duration::MICROSECOND).await;
    assert_eq!(
        jobs::admit(stack.pool(), &*worker).await.unwrap(),
        Admitted::Began(StartedBy::Timer)
    );
    let second = stack.pass().await;
    let began: OffsetDateTime = sqlx::query_scalar(
        "SELECT started_at FROM payment_ledger_pass ORDER BY pass_id DESC LIMIT 1",
    )
    .fetch_one(stack.pool())
    .await
    .unwrap();
    assert!(began >= slot, "{second}");
    assert_eq!(second["started_at"], second["moved_at"], "{second}");
    assert_eq!(second["lease_id"], Value::Null, "{second}");
    assert_eq!(stack.passes().await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_paused_for_seven_days_holds_no_payout_back_keeps_every_finding_open_and_compares_all_of_it_afterwards()
 {
    let stack = Stack::start().await;
    let worker = stack.timed("a", stack.hourly().await);
    let merchant = stack.beside.a_merchant().await;
    let wrong = stack.debited("FAILED").await;
    stack.ended(&worker).await;
    stack.the_last_pass_was(AN_HOUR).await;
    let found = stack.ended(&worker).await;
    assert_eq!(found["result"], "MISMATCH", "{found}");
    assert_eq!(
        stack.open_payments().await,
        [(wrong, "DEBIT_OF_A_FAILED_PAYMENT".to_owned())]
    );
    let before_the_pause = stack.beside.paid_to(&merchant).await;
    stack.beside.service.settle().await;
    assert_eq!(waiting_for_their_payout(&stack).await, [before_the_pause]);

    stack.the_last_pass_was(AN_HOUR).await;
    let open = stack.begun_comparing(&worker).await;
    let pause = paused_for(&stack, &worker, "7 days -1 minute").await;
    ended_after_the_step_it_was_in(&worker, &open).await;
    stopped_by(&stack.pass().await, &pause);
    assert_eq!(
        stack.open_payments().await,
        [(wrong, "DEBIT_OF_A_FAILED_PAYMENT".to_owned())]
    );
    let findings = findings_as_they_are_kept(&stack).await;
    assert_eq!(waiting_for_their_payout(&stack).await, [before_the_pause]);
    let passes = stack.passes().await;

    let mut paid_out = vec![before_the_pause];
    for day in 1..=7 {
        let paid = stack.beside.paid_to(&merchant).await;
        settled_on_the_next_payout_day_of_the_pause(&stack).await;
        assert_eq!(
            stack.beside.service.status_of(paid).await,
            "SETTLED",
            "day {day}"
        );
        paid_out.push(paid);

        assert_eq!(looked(&stack, &worker).await, Admitted::Paused, "day {day}");
        assert_eq!(stack.passes().await, passes, "day {day}");
        assert_eq!(
            findings_as_they_are_kept(&stack).await,
            findings,
            "day {day}"
        );
        assert_eq!(
            waiting_for_their_payout(&stack).await,
            paid_out,
            "day {day}"
        );
        a_day_of_the_pause_goes_by(&stack).await;
    }

    assert_eq!(
        looked(&stack, &worker).await,
        Admitted::Began(StartedBy::Timer)
    );
    let first = stack.pass().await;
    assert_eq!(first["phase"], "ENDED", "{first}");
    assert_eq!(first["stop_asked_by_change"], Value::Null, "{first}");
    stack.the_last_pass_was(AN_HOUR).await;
    let second = stack.ended(&worker).await;

    assert_eq!(stack.passes().await, passes + 2);
    assert_eq!(count(&second, "compared_to"), paid_out[7], "{second}");
    assert_eq!(second["gave_up"], false, "{second}");
    assert_eq!(second["result"], "MISMATCH", "{second}");
    assert_eq!(waiting_for_their_payout(&stack).await, NONE);
    assert_eq!(
        stack.open_payments().await,
        [(wrong, "DEBIT_OF_A_FAILED_PAYMENT".to_owned())]
    );
    let compared = count(&first, "payments_read") + count(&second, "payments_read");
    assert!(compared >= paid_out.len() as i64, "{first} {second}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_that_agrees_with_the_ledger_ends_incomplete_and_never_pass_when_a_pause_comes_before_its_end()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.one("FAILED").await;
    let agreed = stack.compared(&worker).await;
    assert_eq!(agreed["result"], "PASS", "{agreed}");
    assert_eq!(agreed["gave_up"], false, "{agreed}");

    let mut pass = stack.leased(&worker).await;
    while pass.phase != Phase::LookingAgainAtRefunds {
        pass = moved(worker.step(&pass).await.unwrap());
    }
    let before = stack.pass().await;
    let pause = paused(&stack, &worker).await;
    ended_by_a_step(&worker, &pass).await;

    let ended = stack.pass().await;
    stopped_by(&ended, &pause);
    assert_eq!(count(&ended, "steps"), count(&before, "steps"));
    assert_eq!(ended["walked"], true, "{ended}");
    assert_eq!(count(&ended, "findings"), 0, "{ended}");
    assert_eq!(stack.findings().await, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_that_waits_for_the_ledger_is_ended_incomplete_by_the_first_look_after_a_pause_without_a_question()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.one("FAILED").await;
    stack.reads_the_ceiling(&worker).await;
    let faults = &stack.beside.faults;
    faults.fail_with(Some(StatusCode::SERVICE_UNAVAILABLE));
    let waiting = worker.turn().await.unwrap();
    assert!(matches!(waiting, Some(Stepped::Waits(_))), "{waiting:?}");
    let waited = stack.pass().await;
    assert_eq!(waited["ended_at"], Value::Null, "{waited}");
    faults.asked();
    faults.walked();

    let pause = paused(&stack, &worker).await;
    assert_eq!(looked(&stack, &worker).await, Admitted::GoesOn);

    let ended = stack.pass().await;
    stopped_by(&ended, &pause);
    assert_eq!(count(&ended, "steps"), count(&waited, "steps"));
    assert_eq!(faults.asked(), [] as [Vec<String>; 0]);
    assert_eq!(faults.walked(), [] as [String; 0]);
    assert_eq!(looked(&stack, &worker).await, Admitted::Paused);
    assert_eq!(stack.passes().await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_takes_one_step_at_most_after_a_pause_and_the_next_pass_compares_from_where_it_got_to()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let these = stack.these("FAILED", 450).await;
    stack.reads_the_ceiling(&worker).await;
    let pass = stack.begun_comparing(&worker).await;
    let pass = moved(worker.step(&pass).await.unwrap());
    assert_eq!(count(&stack.pass().await, "compared_to"), these[199]);
    let faults = &stack.beside.faults;
    faults.asked();

    let pause = paused(&stack, &worker).await;
    let pass = moved(worker.step(&pass).await.unwrap());
    assert_eq!(faults.asked().len(), 1);
    ended_by_a_step(&worker, &pass).await;

    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(count(&stopped, "compared_to"), these[399], "{stopped}");
    assert_eq!(count(&stopped, "compare_until"), these[449], "{stopped}");
    assert_eq!(counts(&stopped), [400, 400, 0, 0, 0], "{stopped}");
    assert_eq!(faults.asked(), [] as [Vec<String>; 0]);
    assert_eq!(looked(&stack, &worker).await, Admitted::Paused);
    assert_eq!(stack.passes().await, 2);

    the_pause_is_over(&stack).await;
    let next = stack.ended(&worker).await;

    assert_eq!(count(&next, "compare_from"), these[399], "{next}");
    assert_eq!(count(&next, "compared_to"), these[449], "{next}");
    assert_eq!(counts(&next), [50, 50, 0, 0, 0], "{next}");
    assert_eq!(next["gave_up"], false, "{next}");
    assert_eq!(next["stop_asked_by_change"], Value::Null, "{next}");
    assert_eq!(next["result"], "PASS", "{next}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_stopped_in_its_walk_leaves_the_place_and_the_next_pass_walks_from_it_and_keeps_a_finding_once()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.compared(&worker).await;
    stack.posts("order-77", &stack.terms).await;
    stack.fills_the_journal(2 * A_PAGE).await;
    stack.every_entry_is_behind_the_bound().await;

    let pass = stack.leased(&worker).await;
    let pass = moved(worker.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::Walking);
    let half = stack.pass().await;
    assert_eq!(count(&half, "entries_read"), A_PAGE, "{half}");
    let pause = paused(&stack, &worker).await;
    ended_after_the_step_it_was_in(&worker, &pass).await;

    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(stopped["walked"], false, "{stopped}");
    assert_eq!(stopped["walk_from"], half["walk_from"], "{stopped}");
    assert_eq!(count(&stopped, "entries_read"), 2 * A_PAGE, "{stopped}");

    the_pause_is_over(&stack).await;
    let next = stack.ended(&worker).await;

    assert_eq!(next["walk_from"], stopped["walk_from"], "{next}");
    assert_eq!(next["walked"], true, "{next}");
    assert!(count(&next, "entries_read") > 2 * A_PAGE, "{next}");
    assert_eq!(next["result"], "MISMATCH", "{next}");
    let found: Vec<(String, i64)> = stack
        .entries_found()
        .await
        .into_iter()
        .map(|(key, seen, _)| (key, seen))
        .collect();
    assert_eq!(found, [("order-77".to_owned(), 2)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_stopped_while_it_reads_the_old_payments_again_leaves_the_lap_and_the_next_pass_goes_on_from_its_place()
 {
    let stack = Stack::start().await;
    let (hourly, reader) = (stack.worker("a"), stack.reader("b"));
    let old = stack.these("FAILED", 450).await;
    let agreed = stack.compared(&hourly).await;
    assert_eq!(agreed["result"], "PASS", "{agreed}");

    let pass = stack.leased(&reader).await;
    let pass = stack.reads_of_the_lap(&reader, pass, A_STEP_READS).await;
    assert_eq!(count(&stack.lap().await, "payments_read_to"), old[199]);
    let pause = paused(&stack, &reader).await;
    ended_after_the_step_it_was_in(&reader, &pass).await;

    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    let read = stack.lap().await;
    assert_eq!(count(&read, "payments_read_to"), old[399], "{read}");
    assert_eq!(count(&read, "payments_read"), 400, "{read}");
    assert_eq!(stopped["lap_id"], read["lap_id"], "{stopped}");
    assert_eq!(stack.laps().await, std::slice::from_ref(&read));
    assert_eq!(read["ended_at"], Value::Null, "{read}");
    assert_eq!(read["held_by"], Value::Null, "{read}");

    the_pause_is_over(&stack).await;
    let next = stack.ended(&reader).await;

    assert_eq!(next["lap_id"], read["lap_id"], "{next}");
    assert_eq!(counts(&next), [50, 50, 0, 0, 0], "{next}");
    assert_eq!(next["result"], "PASS", "{next}");
    let laps = stack.laps().await;
    assert_eq!(laps.len(), 1, "{laps:?}");
    assert_eq!(count(&laps[0], "payments_read"), 450, "{laps:?}");
    assert_eq!(count(&laps[0], "payments_read_to"), old[449], "{laps:?}");
    assert!(laps[0]["ended_at"].is_string(), "{laps:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_ended_by_a_pause_does_not_count_as_a_check_that_ended_whole() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let metrics = Metrics::default();
    let gauges = PassGauges::new(&metrics);
    stack.one("FAILED").await;
    let agreed = stack.compared(&worker).await;
    assert_eq!(agreed["result"], "PASS", "{agreed}");
    gauges.read(stack.pool()).await.unwrap();
    let checked = gauge(&metrics, CHECKED);
    stack.the_last_pass_was(2 * AN_HOUR).await;
    gauges.read(stack.pool()).await.unwrap();
    assert_eq!(gauge(&metrics, CHECKED), checked - i64::from(2 * AN_HOUR));

    let pass = stack.leased(&worker).await;
    let pause = paused(&stack, &worker).await;
    ended_after_the_step_it_was_in(&worker, &pass).await;
    stopped_by(&stack.pass().await, &pause);

    gauges.read(stack.pool()).await.unwrap();
    assert_eq!(gauge(&metrics, CHECKED), checked - i64::from(2 * AN_HOUR));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_asked_to_stop_is_not_taken_up_by_a_resume_and_a_run_asked_for_before_the_journal_moved_on_is_incomplete()
 {
    let stack = Stack::start().await;
    let worker = stack.timed("a", stack.hourly().await);
    stack.one("FAILED").await;
    let mut holds_the_bound = stack.a_transaction_that_stays_open().await;
    stack
        .posts_in(&mut holds_the_bound, "late", &stack.terms)
        .await;
    let first = stack.ended_as_it_is(&worker).await;
    assert_eq!(first["walked"], true, "{first}");
    stack.the_last_pass_was(AN_HOUR).await;

    let pass = worker.leased().await.unwrap().unwrap();
    let pause = paused(&stack, &worker).await;
    let (request_key, why) = (Uuid::now_v7().to_string(), reason());
    let asked = Asked {
        request_key: &request_key,
        reason: &why,
    };
    jobs::resume(stack.pool(), &*worker, asked)
        .await
        .unwrap()
        .unwrap();
    ended_after_the_step_it_was_in(&worker, &pass).await;
    stopped_by(&stack.pass().await, &pause);
    assert_eq!(looked(&stack, &worker).await, Admitted::Rests);
    assert_eq!(stack.passes().await, 2);

    let request_key = Uuid::now_v7().to_string();
    let asked = Asked {
        request_key: &request_key,
        reason: &why,
    };
    let run = jobs::run_now(stack.pool(), &*worker, asked)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        looked(&stack, &worker).await,
        Admitted::Began(StartedBy::Staff {
            change: run.change_id
        })
    );

    let asked_for = stack.pass().await;
    assert_eq!(asked_for["started_by"], "STAFF", "{asked_for}");
    assert_eq!(asked_for["asked_by_change"], json!(run.change_id));
    assert_eq!(asked_for["stop_asked_by_change"], Value::Null);
    assert_eq!(asked_for["phase"], "ENDED", "{asked_for}");
    assert_eq!(asked_for["result"], "INCOMPLETE", "{asked_for}");
    assert_eq!(asked_for["gave_up"], false, "{asked_for}");
    assert_eq!(asked_for["walk_until"], asked_for["walk_from"]);
    assert_eq!(asked_for["walk_until"], first["walk_until"]);
    let waiting: Option<i64> =
        sqlx::query_scalar("SELECT run_asked_by_change FROM scheduled_job WHERE job_name = $1")
            .bind(JOB)
            .fetch_one(stack.pool())
            .await
            .unwrap();
    assert_eq!(waiting, None);
    assert_eq!(stack.passes().await, 3);
    holds_the_bound.rollback().await.unwrap();
}

async fn stepped_while<F: Future<Output = Change>>(
    worker: &Worker,
    pass: &Pass,
    failed: &Gate,
    pause: impl FnOnce() -> F,
) -> (Stepped, Change) {
    failed.hold_the_next();
    let stepping = tokio::spawn({
        let (worker, pass) = (worker.clone(), pass.clone());
        async move { worker.step(&pass).await }
    });
    failed.reached().await;
    let pause = pause().await;
    failed.let_through();
    (stepping.await.unwrap().unwrap(), pause)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_does_not_ask_whether_the_ledger_lives_once_a_pause_is_kept_while_the_question_about_a_payment_fails()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.one("FAILED").await;
    stack.reads_the_ceiling(&worker).await;
    let comparing = stack.begun_comparing(&worker).await;
    let faults = &stack.beside.faults;
    faults.fail_for([debit_request_id(id)]);
    faults.asked();

    let (stepped, pause) = stepped_while(&worker, &comparing, &faults.failed, || async {
        let pause = paused(&stack, &worker).await;
        assert_eq!(faults.asked(), [[debit_request_id(id)]]);
        pause
    })
    .await;

    assert_eq!(faults.asked(), NOTHING_MORE);
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(count(&stopped, "looked_after"), 0, "{stopped}");
    assert_eq!(stack.open().await, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_does_not_ask_whether_the_ledger_lives_once_a_pause_is_kept_while_the_question_about_a_refund_fails()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let refund = stack.refund(payment, "SUCCEEDED").await;
    stack.reads_the_ceiling(&worker).await;
    let comparing = stack.begun(&worker, Phase::ComparingRefunds).await;
    let refunds = &stack.beside.faults.refunds;
    refunds.fail_for([refund.to_string()]);
    refunds.asked();

    let (stepped, pause) = stepped_while(&worker, &comparing, &refunds.failed, || async {
        let pause = paused(&stack, &worker).await;
        assert_eq!(refunds.asked().len(), 1);
        pause
    })
    .await;

    assert_eq!(refunds.asked(), NOTHING_MORE);
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    stopped_by(&stack.pass().await, &pause);
    assert_eq!(stack.open_of_refunds().await, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_does_not_ask_whether_the_ledger_lives_once_a_pause_is_kept_while_a_page_of_the_walk_fails()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.compared(&worker).await;
    stack.posts("order-77", &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    let faults = &stack.beside.faults;
    faults.pages_follow(|_, _| Some(StatusCode::SERVICE_UNAVAILABLE));
    let mut walking = stack.leased(&worker).await;
    for _ in 0..PAGES_FAIL_BEFORE_THE_LEDGER_IS_ASKED_ABOUT_PAYMENTS {
        walking = moved(worker.step(&walking).await.unwrap());
    }
    assert_eq!(walking.phase, Phase::Walking);
    faults.asked();
    faults.walked();

    let (stepped, pause) = stepped_while(&worker, &walking, &faults.page_failed, || {
        paused(&stack, &worker)
    })
    .await;

    assert_eq!(faults.walked().len(), 1);
    assert_eq!(faults.asked(), NOTHING_MORE);
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(stopped["walked"], false, "{stopped}");
    assert_eq!(stopped["walk_stopped_by"], Value::Null, "{stopped}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_does_not_ask_whether_the_ledger_lives_once_a_pause_is_kept_while_the_question_about_an_entry_fails()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.posts("order-77", &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    stack.compared(&worker).await;
    let found = stack.entries_found().await;
    stack.every_entry_is_behind_the_bound().await;
    let asking = stack.begun(&worker, Phase::LookingAtEntries).await;
    let faults = &stack.beside.faults;
    faults.pages_follow(|_, _| Some(StatusCode::SERVICE_UNAVAILABLE));
    faults.asked();
    faults.walked();

    let (stepped, pause) = stepped_while(&worker, &asking, &faults.page_failed, || {
        paused(&stack, &worker)
    })
    .await;

    assert_eq!(faults.walked().len(), 1);
    assert_eq!(faults.asked(), NOTHING_MORE);
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    stopped_by(&stack.pass().await, &pause);
    assert_eq!(stack.entries_found().await, found);
}

async fn twenty_minutes_into_a_slot(pool: &PgPool) -> PassTiming {
    let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(pool)
        .await
        .unwrap();
    PassTiming {
        start_every: Duration::from_secs(u64::try_from(now.unix_timestamp()).unwrap() - 20 * 60),
        start_after: Duration::ZERO,
        ..AT_ONCE
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_job_tells_its_last_ended_pass_beside_an_open_one_and_a_slot_whose_pass_did_not_start_as_overdue()
 {
    let stack = Stack::start().await;
    let worker = stack.timed("a", twenty_minutes_into_a_slot(stack.pool()).await);
    let slot = worker.definition().schedule.period;
    let read = async || jobs::status(stack.pool(), &*worker).await.unwrap();
    let never_ran = read().await;
    assert_eq!(
        (never_ran.last_run.clone(), never_ran.overdue_slot()),
        (None, None)
    );
    assert_eq!(never_ran.states(), [State::Idle]);

    let first = stack.ended(&worker).await;
    let in_its_slot = read().await;
    let last = in_its_slot.last_run.clone().unwrap();
    assert_eq!(json!(last.run_id), first["pass_id"]);
    assert_eq!(json!(last.result), first["result"]);
    assert_eq!(
        (last.started_by.as_str(), last.stopped, last.failure.clone()),
        ("TIMER", false, None)
    );
    assert!(last.started_at <= last.ended_at, "{last:?}");
    assert_eq!(in_its_slot.overdue_slot(), None);

    sqlx::query(
        "UPDATE payment_ledger_pass SET started_at = started_at - interval '1 hour', \
         moved_at = moved_at - interval '1 hour', ended_at = ended_at - interval '1 hour'",
    )
    .execute(stack.pool())
    .await
    .unwrap();
    let a_slot_later = read().await;
    assert_eq!(
        a_slot_later
            .overdue_slot()
            .map(OffsetDateTime::unix_timestamp),
        Some(i64::try_from(slot.as_secs()).unwrap())
    );
    assert_eq!(a_slot_later.states(), [State::Overdue]);

    let open = worker.leased().await.unwrap().unwrap();
    let running = read().await;
    assert_eq!(running.states(), [State::Running]);
    assert_eq!(
        running.open_run.as_ref().map(|run| run.run_id),
        Some(open.pass_id)
    );
    assert_eq!(
        running.last_run.as_ref().map(|run| run.run_id),
        Some(last.run_id)
    );
    assert_eq!(running.overdue_slot(), None);

    let pause = paused(&stack, &worker).await;
    worker.release(&open).await.unwrap();
    worker.turn().await.unwrap();
    let stopped = read().await;
    let last = stopped.last_run.clone().unwrap();
    assert_eq!(last.run_id, open.pass_id);
    assert_eq!(
        (last.result.as_str(), last.stopped, last.failure),
        ("INCOMPLETE", true, None)
    );
    stopped_by(&stack.pass().await, &pause);
    assert_eq!(stopped.states(), [State::Paused]);
    assert_eq!(stopped.overdue_slot(), None);

    sqlx::query(
        "UPDATE payment_ledger_pass SET result = 'MISMATCH', findings = 1, gave_up = false, walked = true, walk_from = '1', walk_until = '2' WHERE pass_id = $1",
    )
        .bind(open.pass_id)
        .execute(stack.pool())
        .await
        .unwrap();
    let ended_by_an_instance_that_knows_no_pause = read().await.last_run.unwrap();
    assert_eq!(
        (
            ended_by_an_instance_that_knows_no_pause.result.as_str(),
            ended_by_an_instance_that_knows_no_pause.stopped
        ),
        ("MISMATCH", false)
    );
}
