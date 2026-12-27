mod support;

use std::time::Duration;

use jaypay_common::{
    jobs::{self, Admitted, Asked, Change, Job, Refused, StartedBy, State},
    staff::StaffReason,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::passes::{AT_ONCE, READS_AGAIN, Stack, Worker, count, counts, moved};
use time::OffsetDateTime;
use tokio::time::{sleep, timeout};
use uuid::Uuid;
use wallet_service::adapter::{
    ledger::{Held, LedgerStep, TOP_UPS_ASKED_AT_ONCE},
    ledger_pass::{JOB, PassTiming, Phase, Stepped},
    top_up::Stage,
};

const HOURLY: PassTiming = PassTiming {
    start_every: Duration::from_secs(60 * 60),
    ..AT_ONCE
};
const HOLD_THE_JOB: &str = "SELECT job_name FROM scheduled_job WHERE job_name = $1 FOR UPDATE";

fn reason() -> StaffReason {
    StaffReason {
        code: "SYSTEM_FAULT",
        note: "the ledger is restored tonight".to_owned(),
        reference: Some("OPS-1038".to_owned()),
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

async fn looked(stack: &Stack, worker: &Worker) -> Admitted {
    jobs::look(&stack.pool, &**worker).await.unwrap()
}

async fn job(stack: &Stack) -> Value {
    sqlx::query_scalar("SELECT to_jsonb(job) FROM scheduled_job job WHERE job_name = $1")
        .bind(JOB)
        .fetch_one(&stack.pool)
        .await
        .unwrap()
}

async fn changes(stack: &Stack) -> Vec<(String, Option<i64>)> {
    sqlx::query_as("SELECT action, withdrew_change FROM scheduled_job_change ORDER BY change_id")
        .fetch_all(&stack.pool)
        .await
        .unwrap()
}

async fn a_slot_goes_by(stack: &Stack) {
    sqlx::query(
        "UPDATE top_up_ledger_pass SET started_at = started_at - interval '61 minutes', \
         moved_at = moved_at - interval '61 minutes', own_moved_at = own_moved_at - interval '61 minutes'",
    )
    .execute(&stack.pool)
    .await
    .unwrap();
}

async fn the_pause_is_over(stack: &Stack) {
    let over = sqlx::query(
        "UPDATE scheduled_job SET paused_until = clock_timestamp() - interval '1 second' WHERE job_name = $1",
    )
    .bind(JOB)
    .execute(&stack.pool)
    .await
    .unwrap();
    assert_eq!(over.rows_affected(), 1);
}

async fn something_waits_for_a_lock(stack: &Stack) {
    for _ in 0..400 {
        let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_locks WHERE NOT granted")
            .fetch_one(&stack.pool)
            .await
            .unwrap();
        if waiting > 0 {
            return;
        }
        sleep(Duration::from_millis(25)).await;
    }
    panic!("nothing waits for the row of the job");
}

fn stopped_by(pass: &Value, pause: &Change) {
    assert_eq!(pass["phase"], "ENDED", "{pass}");
    assert_eq!(pass["result"], "INCOMPLETE", "{pass}");
    assert_eq!(pass["walk_verified"], false, "{pass}");
    assert_eq!(pass["stop_asked_by_change"], json!(pause.change_id));
    assert_eq!(pass["lease_id"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn instances_that_look_at_once_begin_one_pass_in_a_slot_and_end_it_once() {
    let stack = Stack::start().await;
    let instances: Vec<Worker> = ["a", "b", "c", "d"]
        .into_iter()
        .map(|instance| stack.timed(instance, HOURLY))
        .collect();

    for slot in 1..=5 {
        stack.credited().await;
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
        assert_eq!(counts(&pass), [1, 1, 0, 0, 0, 0], "slot {slot}");
        assert_eq!(pass["started_by"], "TIMER");
        a_slot_goes_by(&stack).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_look_that_waited_for_the_look_of_another_instance_begins_nothing_in_the_slot_that_one_began_in()
 {
    let stack = Stack::start().await;
    let worker = stack.timed("a", HOURLY);
    let mut other = stack.pool.begin().await.unwrap();
    sqlx::query(HOLD_THE_JOB)
        .bind(JOB)
        .execute(&mut *other)
        .await
        .unwrap();

    let waiting = tokio::spawn({
        let (pool, worker) = (stack.pool.clone(), worker.clone());
        async move { jobs::admit(&pool, &*worker).await }
    });
    timeout(Duration::from_secs(10), something_waits_for_a_lock(&stack))
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO top_up_ledger_pass (started_at, moved_at, phase, findings, result, ended_at) \
         VALUES (clock_timestamp(), clock_timestamp(), 'ENDED', 0, 'INCOMPLETE', clock_timestamp())",
    )
    .execute(&mut *other)
    .await
    .unwrap();
    other.commit().await.unwrap();

    assert_eq!(waiting.await.unwrap().unwrap(), Admitted::Rests);
    assert_eq!(stack.passes().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_begun_after_a_wait_for_the_row_of_its_job_started_when_the_wait_was_over() {
    let stack = Stack::start().await;
    let worker = stack.timed("a", HOURLY);
    let mut other = stack.pool.begin().await.unwrap();
    sqlx::query(HOLD_THE_JOB)
        .bind(JOB)
        .execute(&mut *other)
        .await
        .unwrap();

    let waiting = tokio::spawn({
        let (pool, worker) = (stack.pool.clone(), worker.clone());
        async move { jobs::admit(&pool, &*worker).await }
    });
    timeout(Duration::from_secs(10), something_waits_for_a_lock(&stack))
        .await
        .unwrap();
    sleep(Duration::from_millis(200)).await;
    let freed: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *other)
        .await
        .unwrap();
    other.commit().await.unwrap();

    assert_eq!(
        waiting.await.unwrap().unwrap(),
        Admitted::Began(StartedBy::Timer)
    );
    let (after_the_wait, moved_then): (bool, bool) = sqlx::query_as(
        "SELECT started_at >= $1, moved_at = started_at FROM top_up_ledger_pass WHERE ended_at IS NULL",
    )
    .bind(freed)
    .fetch_one(&stack.pool)
    .await
    .unwrap();
    assert!(after_the_wait);
    assert!(moved_then);
    assert_eq!(looked(&stack, &worker).await, Admitted::GoesOn);
    assert_eq!(stack.pass().await["result"], "PASS");
    assert_eq!(looked(&stack, &worker).await, Admitted::Rests);
    assert_eq!(stack.passes().await, 1);
}

#[tokio::test]
async fn a_paused_job_begins_no_pass_and_begins_one_without_a_resume_once_the_pause_is_over() {
    let stack = Stack::start().await;
    let worker = stack.timed("a", HOURLY);

    let pause = paused(&stack, &worker).await;
    assert_eq!(pause.action, "PAUSE");
    assert_eq!(pause.staff, "operator-kim");
    assert_eq!(pause.reason_code, "SYSTEM_FAULT");
    assert_eq!(looked(&stack, &worker).await, Admitted::Paused);
    assert_eq!(stack.passes().await, 0);
    assert_eq!(asked_to_run(&stack, &worker).await, Err(Refused::Paused));

    the_pause_is_over(&stack).await;
    assert_eq!(resumed(&stack, &worker).await, Err(Refused::NotPaused));
    assert_eq!(
        looked(&stack, &worker).await,
        Admitted::Began(StartedBy::Timer)
    );
    let pass = stack.pass().await;
    assert_eq!(pass["result"], "PASS");
    assert_eq!(pass["started_by"], "TIMER");
    assert_eq!(pass["stop_asked_by_change"], Value::Null);
    assert_eq!(changes(&stack).await, [("PAUSE".to_owned(), None)]);
}

#[tokio::test]
async fn a_pass_that_waits_is_ended_incomplete_by_the_first_look_after_a_pause_without_a_question_to_the_ledger()
 {
    let stack = Stack::start().await;
    let worker = stack.timed("a", HOURLY);
    stack.credited().await;
    let waiting = worker.leased().await.unwrap().unwrap();
    worker.release(&waiting).await.unwrap();
    let asked = stack.asked().await;

    let pause = paused(&stack, &worker).await;
    assert_eq!(
        stack.pass().await["stop_asked_by_change"],
        json!(pause.change_id)
    );
    assert_eq!(looked(&stack, &worker).await, Admitted::GoesOn);

    stopped_by(&stack.pass().await, &pause);
    assert_eq!(stack.asked().await, asked);
    assert_eq!(looked(&stack, &worker).await, Admitted::Paused);
    assert_eq!(stack.passes().await, 1);
    assert_eq!(stack.listed().await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_asks_the_ledger_nothing_more_once_a_pause_is_kept_while_the_ledger_answers_its_step()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    stack.credited().await;
    let reads = &stack.money.faults.reads;

    reads.asked.hold_the_next();
    let looking = tokio::spawn({
        let (pool, worker) = (stack.pool.clone(), worker.clone());
        async move { jobs::look(&pool, &*worker).await }
    });
    reads.asked.reached().await;
    let pause = paused(&stack, &worker).await;
    let asked = stack.asked().await;
    reads.asked.let_through();

    assert_eq!(
        looking.await.unwrap().unwrap(),
        Admitted::Began(StartedBy::Timer)
    );
    let pass = stack.pass().await;
    stopped_by(&pass, &pause);
    assert_eq!(stack.asked().await, asked);
    assert_eq!(count(&pass, "entries_of_top_ups"), 1);
    assert_eq!(count(&pass, "top_ups_read"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_does_not_ask_whether_the_ledger_lives_once_a_pause_is_kept_while_a_question_fails()
{
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.at(&Stage::Charging).await;
    let comparing = stack.walked(&worker).await;
    let reads = &stack.money.faults.reads;
    reads.fail_for(std::slice::from_ref(&id));

    reads.failed.hold_the_next();
    let stepping = tokio::spawn({
        let (worker, comparing) = (worker.clone(), comparing.clone());
        async move { worker.step(&comparing).await }
    });
    reads.failed.reached().await;
    let pause = paused(&stack, &worker).await;
    let asked = stack.asked().await;
    reads.failed.let_through();
    let stepped = stepping.await.unwrap().unwrap();

    assert_eq!(stack.asked().await, asked);
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    stopped_by(&stack.pass().await, &pause);
    assert_eq!(stack.listed().await, [id]);
}

#[tokio::test]
async fn a_pass_takes_one_step_at_most_after_a_pause_and_the_next_pass_compares_what_it_left() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let ids: Vec<String> = (0..=TOP_UPS_ASKED_AT_ONCE)
        .map(|_| Uuid::new_v4().to_string())
        .collect();
    stack.these(&ids, &Stage::Charging).await;
    let comparing = stack.walked(&worker).await;
    assert_eq!(comparing.phase, Phase::Comparing);
    assert_eq!(stack.pass().await["walked"], true);

    let pause = paused(&stack, &worker).await;
    let asked = stack.asked().await;
    let marked = moved(worker.step(&comparing).await.unwrap());
    assert_eq!(stack.asked().await, asked + 1);
    let ended = worker.step(&marked).await.unwrap();

    assert!(matches!(ended, Stepped::Ended(_)), "{ended:?}");
    assert_eq!(stack.asked().await, asked + 1);
    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(stopped["walked"], true);
    assert_eq!(
        count(&stopped, "top_ups_read"),
        TOP_UPS_ASKED_AT_ONCE as i64
    );
    assert_eq!(count(&stopped, "not_compared"), 0);

    resumed(&stack, &worker).await.unwrap();
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS");
    assert_eq!(next["stop_asked_by_change"], Value::Null);
    assert_eq!(next["entries_from"], stopped["entries_until"]);
    assert_eq!(
        counts(&next),
        [ids.len() as i64, 0, ids.len() as i64, 0, 0, 0]
    );
}

#[tokio::test]
async fn a_pass_stopped_after_a_whole_walk_and_before_it_compared_is_incomplete_and_never_pass() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    for _ in 0..3 {
        stack.credited().await;
    }
    let comparing = stack.walked(&worker).await;
    let walked = stack.pass().await;
    assert_eq!(walked["walked"], true);
    assert_ne!(walked["entries_until"], walked["entries_from"]);
    assert_eq!(count(&walked, "not_compared"), 0);

    let pause = paused(&stack, &worker).await;
    worker.release(&comparing).await.unwrap();
    assert_eq!(looked(&stack, &worker).await, Admitted::GoesOn);

    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(count(&stopped, "top_ups_read"), 0);
    assert_eq!(stack.listed().await.len(), 3);

    resumed(&stack, &worker).await.unwrap();
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS");
    assert_eq!(counts(&next), [3, 3, 0, 0, 0, 0]);
    assert_eq!(stack.listed().await, Vec::<String>::new());
}

#[tokio::test]
async fn a_pass_stopped_in_its_walk_leaves_the_place_and_the_next_pass_walks_the_same_range_and_keeps_a_finding_once()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let place = stack.place().await;
    let alone = Uuid::new_v4().to_string();
    stack
        .carried(&alone, LedgerStep::Hold(Held::RefusedCharge), 7_000)
        .await;
    stack.journals("g", 1_000).await;
    stack.journals("k", 1_000).await;
    let reads = &stack.money.faults.reads;

    let walking = worker.leased().await.unwrap().unwrap();
    let walking = moved(worker.step(&walking).await.unwrap());
    assert_eq!(stack.open().await.len(), 1);
    let pause = paused(&stack, &worker).await;
    let pages = reads.asked_for_entries();
    let marked = moved(worker.step(&walking).await.unwrap());
    assert_eq!(marked.phase, Phase::Walking);
    let ended = worker.step(&marked).await.unwrap();

    assert!(matches!(ended, Stepped::Ended(_)), "{ended:?}");
    assert_eq!(reads.asked_for_entries(), pages + 1);
    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(stopped["walked"], false);
    assert_eq!(stack.place().await, place);
    assert_eq!(stack.kept().await.len(), 1);

    resumed(&stack, &worker).await.unwrap();
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "MISMATCH");
    assert_eq!(next["entries_from"], stopped["entries_from"]);
    assert_eq!(next["walk_verified"], true);
    assert_eq!(reads.asked_for_entries(), pages + 1 + 3);
    let kept = stack.kept().await;
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (kept[0].request_id.as_str(), kept[0].passes_seen),
        (alone.as_str(), 2)
    );
    assert_eq!(count(&next, "findings"), 1);
}

#[tokio::test]
async fn a_pass_stopped_while_it_reads_the_old_ones_again_is_incomplete_and_the_next_pass_goes_on_from_the_place_of_the_lap()
 {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let old = stack.agreed_long_ago(&hourly, 3).await;
    stack.journals("g", 1_500).await;
    assert_eq!(stack.ended(&hourly).await["result"], "PASS");
    let reads = &stack.money.faults.reads;

    let took_the_lap = stack.reads_the_lap(&reading).await;
    let read_the_top_ups = moved(reading.step(&took_the_lap).await.unwrap());
    let begun = stack.lap().await;
    assert_eq!(begun["top_ups_read_to"], json!(old.last()));
    assert_eq!(begun["entries_read_to"], Value::Null);
    let pause = paused(&stack, &reading).await;
    let pages = reads.asked_for_old_entries();
    let marked = moved(reading.step(&read_the_top_ups).await.unwrap());
    let ended = reading.step(&marked).await.unwrap();

    assert!(matches!(ended, Stepped::Ended(_)), "{ended:?}");
    assert_eq!(reads.asked_for_old_entries(), pages + 1);
    let stopped = stack.pass().await;
    stopped_by(&stopped, &pause);
    assert_eq!(stopped["walked"], true);
    assert_eq!(count(&stopped, "not_compared"), 0);
    let kept = stack.lap().await;
    assert_eq!(kept["lap_id"], begun["lap_id"]);
    assert_eq!(kept["ended_at"], Value::Null);
    assert_eq!(kept["held_by"], Value::Null);
    assert_eq!(kept["top_ups_read"], 3);
    assert_eq!(kept["entries_read"], 1_000);
    assert!(kept["entries_read_to"].is_string(), "{kept}");

    resumed(&stack, &reading).await.unwrap();
    let next = stack.ended(&reading).await;
    assert_eq!(next["result"], "PASS");
    assert_eq!(next["lap_id"], begun["lap_id"]);
    assert_eq!(reads.asked_for_old_entries(), pages + 2);
    let read = stack.lap().await;
    assert!(read["ended_at"].is_string(), "{read}");
    assert_eq!(read["top_ups_read"], 3);
    assert_eq!(stack.laps().await, 1);
}

#[tokio::test]
async fn a_pass_asked_to_stop_is_not_taken_up_by_a_resume_and_only_a_run_asked_for_begins_another_in_its_slot()
 {
    let stack = Stack::start().await;
    let worker = stack.timed("a", HOURLY);
    stack.credited().await;
    let waiting = worker.leased().await.unwrap().unwrap();
    worker.release(&waiting).await.unwrap();

    let pause = paused(&stack, &worker).await;
    assert_eq!(asked_to_run(&stack, &worker).await, Err(Refused::Paused));
    let resume = resumed(&stack, &worker).await.unwrap();
    assert_eq!(resume.action, "RESUME");
    assert_eq!(asked_to_run(&stack, &worker).await, Err(Refused::Running));
    assert_eq!(looked(&stack, &worker).await, Admitted::GoesOn);
    stopped_by(&stack.pass().await, &pause);
    assert_eq!(looked(&stack, &worker).await, Admitted::Rests);
    assert_eq!(stack.passes().await, 1);

    let run = asked_to_run(&stack, &worker).await.unwrap();
    assert_eq!(run.action, "RUN_NOW");
    assert_eq!(
        job(&stack).await["run_asked_by_change"],
        json!(run.change_id)
    );
    assert_eq!(
        looked(&stack, &worker).await,
        Admitted::Began(StartedBy::Staff {
            change: run.change_id
        })
    );
    let asked_for = stack.pass().await;
    assert_eq!(asked_for["result"], "PASS");
    assert_eq!(asked_for["started_by"], "STAFF");
    assert_eq!(asked_for["asked_by_change"], json!(run.change_id));
    assert_eq!(counts(&asked_for), [1, 1, 0, 0, 0, 0]);
    assert_eq!(job(&stack).await["run_asked_by_change"], Value::Null);
    assert_eq!(looked(&stack, &worker).await, Admitted::Rests);
    assert_eq!(stack.passes().await, 2);
}

#[tokio::test]
async fn a_run_asked_for_before_a_slot_is_the_one_pass_of_that_slot_and_a_second_request_waits_with_the_first()
 {
    let stack = Stack::start().await;
    let worker = stack.timed("a", HOURLY);
    assert_eq!(
        looked(&stack, &worker).await,
        Admitted::Began(StartedBy::Timer)
    );
    a_slot_goes_by(&stack).await;

    let run = asked_to_run(&stack, &worker).await.unwrap();
    assert_eq!(asked_to_run(&stack, &worker).await, Ok(run.clone()));
    assert_eq!(
        looked(&stack, &worker).await,
        Admitted::Began(StartedBy::Staff {
            change: run.change_id
        })
    );
    assert_eq!(looked(&stack, &worker).await, Admitted::Rests);
    assert_eq!(stack.passes().await, 2);
    assert_eq!(changes(&stack).await, [("RUN_NOW".to_owned(), None)]);

    for (started_by, change) in [
        ("STAFF", None),
        ("TIMER", Some(run.change_id)),
        ("OTHER", None),
    ] {
        let refused = sqlx::query(
            "INSERT INTO top_up_ledger_pass (started_by, asked_by_change, phase, findings, result, ended_at) \
             VALUES ($1, $2, 'ENDED', 0, 'INCOMPLETE', now())",
        )
        .bind(started_by)
        .bind(change)
        .execute(&stack.pool)
        .await
        .unwrap_err()
        .to_string();
        assert!(refused.contains("top_up_ledger_pass_sta"), "{refused}");
    }
}

#[tokio::test]
async fn a_pause_withdraws_the_run_that_was_asked_for_and_a_resume_brings_none_back() {
    let stack = Stack::start().await;
    let worker = stack.timed("a", HOURLY);
    assert_eq!(
        looked(&stack, &worker).await,
        Admitted::Began(StartedBy::Timer)
    );
    let run = asked_to_run(&stack, &worker).await.unwrap();

    let pause = paused(&stack, &worker).await;
    assert_eq!(pause.withdrew_change, Some(run.change_id));
    let held = job(&stack).await;
    assert_eq!(held["run_asked_by_change"], Value::Null);
    assert_eq!(held["paused_by_change"], json!(pause.change_id));
    resumed(&stack, &worker).await.unwrap();

    assert_eq!(looked(&stack, &worker).await, Admitted::Rests);
    assert_eq!(stack.passes().await, 1);
    assert_eq!(
        changes(&stack).await,
        [
            ("RUN_NOW".to_owned(), None),
            ("PAUSE".to_owned(), Some(run.change_id)),
            ("RESUME".to_owned(), None)
        ]
    );
    let held = job(&stack).await;
    assert_eq!(
        (&held["paused_until"], &held["paused_by_change"]),
        (&Value::Null, &Value::Null)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_action_asked_twice_under_one_key_is_kept_once_and_the_key_is_refused_for_another_action()
 {
    let stack = Stack::start().await;
    let worker = stack.timed("a", HOURLY);
    let until = in_the_database(&stack.pool, "2 hours").await;
    let (request_key, reason) = (asked_once(), reason());

    let asking: Vec<_> = (0..4)
        .map(|_| {
            let (pool, worker) = (stack.pool.clone(), worker.clone());
            let (request_key, reason) = (request_key.clone(), reason.clone());
            tokio::spawn(async move {
                let asked = Asked {
                    request_key: &request_key,
                    reason: &reason,
                };
                jobs::pause(&pool, &*worker, asked, until).await
            })
        })
        .collect();
    let mut kept = Vec::new();
    for asked in asking {
        kept.push(asked.await.unwrap().unwrap().unwrap());
    }
    assert!(kept.iter().all(|change| *change == kept[0]), "{kept:?}");
    assert_eq!(changes(&stack).await, [("PAUSE".to_owned(), None)]);
    assert_eq!(kept[0].request_key, request_key);
    assert_eq!(
        job(&stack).await["paused_by_change"],
        json!(kept[0].change_id)
    );

    let asked = Asked {
        request_key: &request_key,
        reason: &reason,
    };
    let other_end = in_the_database(&stack.pool, "3 hours").await;
    assert_eq!(
        jobs::pause(&stack.pool, &*worker, asked, other_end)
            .await
            .unwrap(),
        Err(Refused::KeyOfAnotherRequest)
    );
    assert_eq!(
        jobs::resume(&stack.pool, &*worker, asked).await.unwrap(),
        Err(Refused::KeyOfAnotherRequest)
    );
    let another = StaffReason {
        staff: "operator-lee".to_owned(),
        ..reason.clone()
    };
    let by_another = Asked {
        request_key: &request_key,
        reason: &another,
    };
    assert_eq!(
        jobs::pause(&stack.pool, &*worker, by_another, until)
            .await
            .unwrap(),
        Err(Refused::KeyOfAnotherRequest)
    );
    let resume = resumed(&stack, &worker).await.unwrap();
    assert_eq!(
        jobs::pause(&stack.pool, &*worker, asked, until)
            .await
            .unwrap(),
        Ok(kept[0].clone())
    );
    assert_eq!(job(&stack).await["paused_by_change"], Value::Null);
    assert_eq!(
        changes(&stack).await,
        [("PAUSE".to_owned(), None), ("RESUME".to_owned(), None)]
    );
    assert!(resume.change_id > kept[0].change_id);
}

#[tokio::test]
async fn a_pause_ends_within_seven_days_of_the_clock_of_the_database() {
    let stack = Stack::start().await;
    let worker = stack.timed("a", HOURLY);
    let reason = reason();

    for outside in ["-1 second", "7 days 1 minute"] {
        let until = in_the_database(&stack.pool, outside).await;
        let request_key = asked_once();
        let asked = Asked {
            request_key: &request_key,
            reason: &reason,
        };
        assert_eq!(
            jobs::pause(&stack.pool, &*worker, asked, until)
                .await
                .unwrap(),
            Err(Refused::PauseDoesNotEndWithinSevenDays),
            "{outside}"
        );
    }
    assert_eq!(changes(&stack).await, []);
    assert_eq!(job(&stack).await["paused_until"], Value::Null);

    let until = in_the_database(&stack.pool, "6 days 23 hours").await;
    let request_key = asked_once();
    let asked = Asked {
        request_key: &request_key,
        reason: &reason,
    };
    let pause = jobs::pause(&stack.pool, &*worker, asked, until)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pause.paused_until, Some(until));
}

#[tokio::test]
async fn an_instance_that_lost_its_lease_ends_nothing_and_the_holder_ends_the_pass_incomplete_after_a_pause()
 {
    let stack = Stack::start().await;
    let (first, second) = (stack.worker("a"), stack.worker("b"));
    for _ in 0..3 {
        stack.credited().await;
    }
    let lost = stack.walked(&first).await;
    stack.lease_runs_out().await;
    let held = second.leased().await.unwrap().unwrap();
    let pause = paused(&stack, &first).await;

    assert_eq!(first.step(&lost).await.unwrap(), Stepped::Lost);
    let open = stack.pass().await;
    assert_eq!(open["ended_at"], Value::Null);
    assert_eq!(open["leased_by"], "b");
    assert_eq!(count(&open, "top_ups_read"), 0);

    let marked = moved(second.step(&held).await.unwrap());
    let ended = second.step(&marked).await.unwrap();
    assert!(matches!(ended, Stepped::Ended(_)), "{ended:?}");
    stopped_by(&stack.pass().await, &pause);
    assert_eq!(first.step(&lost).await.unwrap(), Stepped::Lost);
    assert_eq!(stack.pass().await["result"], "INCOMPLETE");
}

#[tokio::test]
async fn a_pass_whose_holder_died_in_a_step_stays_open_until_its_lease_is_over_and_then_ends_without_a_question()
 {
    let stack = Stack::start().await;
    let (died, other) = (stack.timed("a", HOURLY), stack.timed("b", HOURLY));
    for _ in 0..3 {
        stack.credited().await;
    }
    stack.walked(&died).await;
    let pause = paused(&stack, &other).await;
    let asked = stack.asked().await;

    assert_eq!(looked(&stack, &other).await, Admitted::GoesOn);
    let open = stack.pass().await;
    assert_eq!(open["ended_at"], Value::Null);
    assert_eq!(open["leased_by"], "a");
    assert_eq!(open["stop_asked_by_change"], json!(pause.change_id));

    stack.lease_runs_out().await;
    assert_eq!(looked(&stack, &other).await, Admitted::GoesOn);
    stopped_by(&stack.pass().await, &pause);
    assert_eq!(stack.asked().await, asked);
    assert_eq!(looked(&stack, &other).await, Admitted::Paused);
    assert_eq!(stack.passes().await, 1);
}

async fn twenty_minutes_into_a_slot(pool: &PgPool) -> PassTiming {
    let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(pool)
        .await
        .unwrap();
    PassTiming {
        start_every: Duration::from_secs(u64::try_from(now.unix_timestamp()).unwrap() - 20 * 60),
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
        "UPDATE top_up_ledger_pass SET started_at = started_at - interval '1 hour', \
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

    sqlx::query(
        "UPDATE top_up_ledger_pass SET result = 'MISMATCH', findings = 1, walk_verified = true WHERE pass_id = $1",
    )
        .bind(open.pass_id)
        .execute(&stack.pool)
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
