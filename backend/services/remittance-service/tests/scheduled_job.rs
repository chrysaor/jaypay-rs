mod support;

use std::time::Duration;

use jaypay_common::{
    jobs::{self, Admitted, Asked, Change, Job, Refused, State},
    staff::StaffReason,
};
use remittance_service::adapter::{
    ledger::REMITTANCES_ASKED_AT_ONCE,
    ledger_pass::{JOB, LedgerPass, PassTiming, Phase, Stepped},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::passes::{AMOUNT, AT_ONCE, READS_AGAIN, Stack, Worker, count, counts, moved, ordered};
use time::OffsetDateTime;
use uuid::Uuid;

const HOURLY: PassTiming = PassTiming {
    start_every: Duration::from_secs(60 * 60),
    start_after: Duration::from_secs(15 * 60),
    ..AT_ONCE
};

fn reason() -> StaffReason {
    StaffReason {
        code: "SYSTEM_FAULT",
        note: "the ledger is restored tonight".to_owned(),
        reference: Some("OPS-899".to_owned()),
        staff: "operator-kim".to_owned(),
    }
}

fn asked_once() -> String {
    Uuid::now_v7().to_string()
}

async fn in_the_database(pool: &PgPool, after: &str) -> OffsetDateTime {
    sqlx::query_scalar("SELECT clock_timestamp() + $1::text::interval")
        .bind(after)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn paused(stack: &Stack, worker: &Worker) -> Change {
    let until = in_the_database(&stack.pool, "1 hour").await;
    let (request_key, reason) = (asked_once(), reason());
    let asked = Asked {
        request_key: &request_key,
        reason: &reason,
    };
    jobs::pause(&stack.pool, &**worker, asked, until)
        .await
        .unwrap()
        .unwrap()
}

async fn resumed(stack: &Stack, worker: &Worker) -> Result<Change, Refused> {
    let (request_key, reason) = (asked_once(), reason());
    let asked = Asked {
        request_key: &request_key,
        reason: &reason,
    };
    jobs::resume(&stack.pool, &**worker, asked).await.unwrap()
}

async fn asked_to_run(stack: &Stack, worker: &Worker) -> Result<Change, Refused> {
    let (request_key, reason) = (asked_once(), reason());
    let asked = Asked {
        request_key: &request_key,
        reason: &reason,
    };
    jobs::run_now(&stack.pool, &**worker, asked).await.unwrap()
}

async fn a_slot_goes_by(stack: &Stack) {
    sqlx::query(
        "UPDATE remittance_ledger_pass SET started_at = started_at - interval '61 minutes', \
         moved_at = moved_at - interval '61 minutes'",
    )
    .execute(&stack.pool)
    .await
    .unwrap();
}

fn stopped_by(pass: &Value, pause: &Change) {
    assert_eq!(pass["phase"], "ENDED", "{pass}");
    assert_eq!(pass["result"], "INCOMPLETE", "{pass}");
    assert_eq!(pass["stop_asked_by_change"], json!(pause.change_id));
    assert_eq!(pass["lease_id"], Value::Null);
}

#[tokio::test]
async fn the_tables_of_the_job_are_those_of_every_scheduled_job_and_hold_the_check_of_the_remittances()
 {
    let stack = Stack::start().await;
    let columns: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT table_name::text, column_name::text, data_type::text, is_nullable::text \
         FROM information_schema.columns WHERE table_name IN ('scheduled_job', 'scheduled_job_change') \
         ORDER BY table_name, ordinal_position",
    )
    .fetch_all(&stack.pool)
    .await
    .unwrap();
    let ours = include_str!("../migrations/0011_remittance_ledger_pass.sql");
    let theirs = include_str!("../../wallet-service/migrations/0018_scheduled_job.sql");
    let shared = |migration: &'static str| {
        let from = migration.find("CREATE TABLE scheduled_job (").unwrap();
        let until = migration.find("INSERT INTO scheduled_job").unwrap();
        &migration[from..until]
    };

    assert_eq!(shared(ours), shared(theirs));
    assert!(columns.len() > 8, "{columns:?}");
    let jobs: Vec<String> = sqlx::query_scalar("SELECT job_name FROM scheduled_job")
        .fetch_all(&stack.pool)
        .await
        .unwrap();
    assert_eq!(jobs, [JOB]);
    assert_eq!(JOB, "check-remittances-against-the-ledger");
}

#[tokio::test(flavor = "multi_thread")]
async fn instances_that_look_at_once_begin_one_pass_in_a_slot_and_end_it_once() {
    let stack = Stack::start().await;
    let instances: Vec<Worker> = ["a", "b", "c", "d"]
        .into_iter()
        .map(|instance| stack.timed(instance, HOURLY))
        .collect();
    stack.completed(AMOUNT).await;
    let still = stack.requested().await;

    for slot in 1..=5 {
        let looking: Vec<_> = instances
            .iter()
            .map(|instance| {
                let (pool, instance) = (stack.pool.clone(), instance.clone());
                tokio::spawn(async move { jobs::look(&pool, &*instance).await })
            })
            .collect();
        let mut began = 0;
        for looked in looking {
            if matches!(looked.await.unwrap().unwrap(), Admitted::Began(_)) {
                began += 1;
            }
        }

        assert_eq!(began, 1, "slot {slot}");
        assert_eq!(stack.passes().await, slot);
        let pass = stack.pass().await;
        assert_eq!(pass["result"], "PASS", "slot {slot}: {pass}");
        assert_eq!(
            count(&pass, "remittances_read"),
            if slot == 1 { 2 } else { 1 }
        );
        assert_eq!(pass["started_by"], "TIMER");
        assert_eq!(stack.listed().await, [still]);
        a_slot_goes_by(&stack).await;
    }
}

#[tokio::test]
async fn a_paused_job_begins_no_pass_and_a_run_asked_for_is_begun_by_the_change_that_asked() {
    let stack = Stack::start().await;
    let worker = stack.timed("a", HOURLY);

    let pause = paused(&stack, &worker).await;
    assert_eq!(worker.turn().await.unwrap(), None);
    assert_eq!(stack.passes().await, 0);
    assert_eq!(pause.action, "PAUSE");

    resumed(&stack, &worker).await.unwrap();
    let first = stack.ended(&worker).await;
    assert_eq!(first["started_by"], "TIMER");
    assert_eq!(worker.turn().await.unwrap(), None);

    let run = asked_to_run(&stack, &worker).await.unwrap();
    let asked_for = stack.ended(&worker).await;
    assert_eq!(asked_for["started_by"], "STAFF");
    assert_eq!(asked_for["asked_by_change"], json!(run.change_id));
    assert_eq!(asked_for["result"], "PASS");
    assert_eq!(stack.passes().await, 2);
}

#[tokio::test]
async fn a_pass_that_waits_is_ended_incomplete_by_the_first_look_after_a_pause_without_a_question_to_the_ledger()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let sent = stack.completed(AMOUNT).await;
    let comparing = stack.walked(&worker).await;
    worker.release(&comparing).await.unwrap();

    let pause = paused(&stack, &worker).await;
    let asked = stack.asked();
    let looked = jobs::look(&stack.pool, &*worker).await.unwrap();

    assert_eq!(looked, Admitted::GoesOn);
    assert_eq!(stack.asked(), asked);
    assert_eq!(
        jobs::look(&stack.pool, &*worker).await.unwrap(),
        Admitted::Paused
    );
    assert_eq!(stack.passes().await, 1);
    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(stopped["walked"], true);
    assert_eq!(counts(&stopped), [0, 0, 0, 0, 0]);
    assert_eq!(count(&stopped, "findings"), 0);
    assert_eq!(stack.listed().await, [sent.id]);

    resumed(&stack, &worker).await.unwrap();
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(next["stop_asked_by_change"], Value::Null);
    assert_eq!(next["entries_from"], stopped["entries_until"]);
    assert!(stack.listed().await.is_empty());
}

#[tokio::test]
async fn a_pass_asks_the_ledger_nothing_more_once_a_pause_is_kept_while_the_ledger_answers_its_step()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let ids: Vec<Uuid> = (0..=REMITTANCES_ASKED_AT_ONCE)
        .map(|place| ordered(9, place))
        .collect();
    stack.these(&ids, "REQUESTED").await;
    let comparing = stack.walked(&worker).await;
    let reads = &stack.money.reads;

    reads.answered.hold_the_next();
    let stepping = tokio::spawn({
        let (worker, comparing) = (worker.clone(), comparing.clone());
        async move { worker.step(&comparing).await }
    });
    reads.answered.reached().await;
    let pause = paused(&stack, &worker).await;
    let asked = stack.asked();
    reads.answered.let_through();
    let marked = moved(stepping.await.unwrap().unwrap());
    let ended = worker.step(&marked).await.unwrap();

    assert!(matches!(ended, Stepped::Ended(_)), "{ended:?}");
    assert_eq!(stack.asked(), asked);
    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(
        counts(&stopped),
        [
            REMITTANCES_ASKED_AT_ONCE as i64,
            0,
            REMITTANCES_ASKED_AT_ONCE as i64,
            0,
            0
        ]
    );
    assert_eq!(stack.listed().await.len(), ids.len());

    resumed(&stack, &worker).await.unwrap();
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(count(&next, "remittances_read"), ids.len() as i64);
}

#[tokio::test]
async fn a_pass_does_not_ask_whether_the_ledger_lives_once_a_pause_is_kept_while_a_question_fails()
{
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.requested().await;
    let comparing = stack.walked(&worker).await;
    assert_eq!(comparing.phase, Phase::Comparing);
    let reads = &stack.money.reads;
    reads.fail_for(&[id.to_string()]);

    reads.failed.hold_the_next();
    let stepping = tokio::spawn({
        let (worker, comparing) = (worker.clone(), comparing.clone());
        async move { worker.step(&comparing).await }
    });
    reads.failed.reached().await;
    let pause = paused(&stack, &worker).await;
    let asked = stack.asked();
    reads.failed.let_through();
    let stepped = stepping.await.unwrap().unwrap();

    assert_eq!(stack.asked(), asked);
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    stopped_by(&stack.pass().await, &pause);
    assert_eq!(counts(&stack.pass().await), [0, 0, 0, 0, 0]);
    assert_eq!(stack.listed().await, [id]);
}

#[tokio::test]
async fn a_pass_stopped_after_a_whole_walk_and_a_whole_comparison_is_incomplete_and_never_pass_or_mismatch()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let sent = stack.to_a_member(AMOUNT).await;
    stack
        .debited(&sent.id.to_string(), sent.sender, AMOUNT, false)
        .await;
    stack.stored(&sent, "COMPLETED").await;
    let comparing = stack.walked(&worker).await;
    let compared = moved(worker.step(&comparing).await.unwrap());
    let looking_again = moved(worker.step(&compared).await.unwrap());
    assert_eq!(looking_again.phase, Phase::LookingAgain);

    let pause = paused(&stack, &worker).await;
    worker.release(&looking_again).await.unwrap();
    let asked = stack.asked();
    let looked = jobs::look(&stack.pool, &*worker).await.unwrap();

    assert_eq!(looked, Admitted::GoesOn);
    assert_eq!(stack.asked(), asked);
    assert_eq!(
        jobs::look(&stack.pool, &*worker).await.unwrap(),
        Admitted::Paused
    );
    assert_eq!(stack.passes().await, 1);
    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(stopped["walked"], true);
    assert_eq!(counts(&stopped), [1, 0, 0, 1, 0]);
    assert_eq!(count(&stopped, "findings"), 1);
    assert_eq!(
        stack.open().await,
        [(sent.id.to_string(), "MISSING".to_owned())]
    );
}

#[tokio::test]
async fn a_pass_stopped_in_its_walk_leaves_the_place_and_the_next_pass_walks_the_same_range() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let place = stack.place().await;
    let alone = stack.orphan().await;

    a_slot_goes_by(&stack).await;
    assert!(matches!(
        jobs::admit(&stack.pool, &*worker).await.unwrap(),
        Admitted::Began(_)
    ));
    let pause = paused(&stack, &worker).await;
    let walking = LedgerPass::leased(&worker).await.unwrap().unwrap();
    assert_eq!(walking.phase, Phase::Walking);
    let asked = stack.asked();
    let ended = worker.step(&walking).await.unwrap();

    assert!(matches!(ended, Stepped::Ended(_)), "{ended:?}");
    assert_eq!(stack.asked(), asked);
    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(stopped["walked"], false);
    assert_eq!(stack.place().await, place);
    assert!(stack.open().await.is_empty());

    resumed(&stack, &worker).await.unwrap();
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "MISMATCH", "{next}");
    assert_eq!(next["entries_from"], place["walk_from"]);
    assert_eq!(
        stack.open().await,
        [(alone, "ENTRY_WITHOUT_A_REMITTANCE".to_owned())]
    );
}

#[tokio::test]
async fn a_pass_stopped_while_it_reads_the_old_ones_again_is_incomplete_and_the_next_pass_goes_on_from_the_place_of_the_lap()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    let old = stack.at_rest_long_ago(3, 450).await;
    let mut pass = stack.reads_the_lap(&reading).await;
    pass = moved(reading.step(&pass).await.unwrap());

    let pause = paused(&stack, &reading).await;
    let marked = moved(reading.step(&pass).await.unwrap());
    let asked = stack.asked();
    let ended = reading.step(&marked).await.unwrap();

    assert!(matches!(ended, Stepped::Ended(_)), "{ended:?}");
    assert_eq!(stack.asked(), asked);
    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(counts(&stopped), [400, 400, 0, 0, 0]);
    let left = stack.lap().await;
    assert_eq!(left["remittances_read_to"], json!(old[399].to_string()));
    assert_eq!(left["remittances_read"], 400);
    assert_eq!(left["ended_at"], Value::Null);
    assert_eq!(left["held_by"], Value::Null);
    assert_eq!(left["given_up_by"], Value::Null);
    assert_eq!(
        jobs::look(&stack.pool, &*reading).await.unwrap(),
        Admitted::Paused
    );
    assert_eq!(stack.lap().await, left);

    resumed(&stack, &reading).await.unwrap();
    let next = stack.ended(&reading).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(next["lap_id"], 1);
    assert_eq!(counts(&next), [50, 50, 0, 0, 0]);
    let read = stack.lap().await;
    assert_eq!(read["remittances_read"], 450);
    assert!(read["ended_at"].is_string(), "{read}");
    assert_eq!(stack.laps().await, 1);
}

#[tokio::test]
async fn a_lap_does_not_ask_whether_the_ledger_lives_once_a_pause_is_kept_while_its_question_fails_and_stays_where_it_is()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    let old = stack.at_rest_long_ago(3, 1).await;
    let pass = stack.reads_the_lap(&reading).await;
    let reads = &stack.money.reads;
    reads.fail_for(&[old[0].to_string()]);

    reads.failed.hold_the_next();
    let stepping = tokio::spawn({
        let (reading, pass) = (reading.clone(), pass.clone());
        async move { reading.step(&pass).await }
    });
    reads.failed.reached().await;
    let pause = paused(&stack, &reading).await;
    let asked = stack.asked();
    reads.failed.let_through();
    let stepped = stepping.await.unwrap().unwrap();

    assert_eq!(stack.asked(), asked);
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    stopped_by(&stack.pass().await, &pause);
    assert_eq!(counts(&stack.pass().await), [0, 0, 0, 0, 0]);
    let left = stack.lap().await;
    assert_eq!(left["remittances_read_to"], Value::Null);
    assert_eq!(left["remittances_read"], 0);
    assert_eq!(left["held_by"], Value::Null);
    assert_eq!(left["ended_at"], Value::Null);
    assert!(stack.open().await.is_empty());
    assert!(stack.listed().await.is_empty());
}

#[tokio::test]
async fn the_state_of_the_job_tells_the_open_pass_and_the_pause_that_asked_it_to_stop() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let states = async || {
        let status = jobs::status(&stack.pool, &*worker).await.unwrap();
        (status.states(), status.open_run)
    };
    assert_eq!(states().await, (vec![State::Idle], None));

    let pass = worker.leased().await.unwrap().unwrap();
    let (running, open) = states().await;
    assert_eq!(running, [State::Running]);
    let open = open.unwrap();
    assert_eq!(open.run_id, pass.pass_id);
    assert_eq!(open.started_by, "TIMER");
    assert_eq!(open.leased_by.as_deref(), Some("a"));
    assert_eq!(open.stop_asked_by_change, None);

    let pause = paused(&stack, &worker).await;
    let (stopping, open) = states().await;
    assert_eq!(stopping, [State::Paused, State::Stopping]);
    assert_eq!(open.unwrap().stop_asked_by_change, Some(pause.change_id));

    worker.release(&pass).await.unwrap();
    worker.turn().await.unwrap();
    assert_eq!(states().await, (vec![State::Paused], None));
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
    let worker = stack.timed("a", twenty_minutes_into_a_slot(&stack.pool).await);
    let slot = worker.definition().schedule.period;
    let read = async || jobs::status(&stack.pool, &*worker).await.unwrap();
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
        "UPDATE remittance_ledger_pass SET started_at = started_at - interval '1 hour', \
         moved_at = moved_at - interval '1 hour', ended_at = ended_at - interval '1 hour'",
    )
    .execute(&stack.pool)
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
}
