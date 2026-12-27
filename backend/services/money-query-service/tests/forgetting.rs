mod support;

use std::time::Duration;

use jaypay_common::{
    database::Database,
    jobs::{self, Admitted, Asked, Every, StartedBy, State},
    metrics::Metrics,
    staff::StaffReason,
    workers::Workers,
};
use money_query_service::{
    FORGETTING,
    adapter::{
        forgetting::{Batch, Forgetting, JOB, Pace, ToldToEnd},
        persistence::INBOX_CONSUMER,
    },
    forget_in_the_service,
};
use serde_json::Value;
use support::Postgres;
use time::OffsetDateTime;
use uuid::Uuid;

const ONE_AT_ONCE: Pace = Pace {
    at_once: 1,
    ..FORGETTING
};

struct Stack {
    _postgres: Postgres,
    database: Database,
}

impl Stack {
    async fn start() -> Self {
        let postgres = Postgres::start().await;
        let database = postgres.database().await;
        database.migrate(postgres.migrations()).await.unwrap();
        Self {
            _postgres: postgres,
            database,
        }
    }

    fn worker(&self, instance: &str) -> (Forgetting, ToldToEnd) {
        let told = ToldToEnd::default();
        (
            Forgetting::new(
                self.database.pool().clone(),
                instance.to_owned(),
                ONE_AT_ONCE,
                told.clone(),
            ),
            told,
        )
    }

    async fn handled(&self, long_ago: usize, lately: usize) {
        for (count, ago) in [(long_ago, "31 days"), (lately, "29 days")] {
            for _ in 0..count {
                sqlx::query(
                    "INSERT INTO outlast_inbox (consumer, message_id, received_at) \
                     VALUES ($1, $2, now() - $3::text::interval)",
                )
                .bind(INBOX_CONSUMER)
                .bind(Uuid::now_v7())
                .bind(ago)
                .execute(self.database.pool())
                .await
                .unwrap();
            }
        }
    }

    async fn kept(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM outlast_inbox")
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn runs(&self) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT to_jsonb(run) FROM scheduled_job_run run WHERE job_name = $1 ORDER BY run_id",
        )
        .bind(JOB)
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn slot(&self) -> OffsetDateTime {
        let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(self.database.pool())
            .await
            .unwrap();
        FORGETTING.every.slot_of(now)
    }

    async fn late_by(&self, instance: &str, minutes: u64) -> (Forgetting, ToldToEnd) {
        let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(self.database.pool())
            .await
            .unwrap();
        let every = Every {
            period: Duration::from_secs(
                u64::try_from(now.unix_timestamp()).unwrap() - minutes * 60,
            ),
            offset: Duration::ZERO,
        };
        let told = ToldToEnd::default();
        (
            Forgetting::new(
                self.database.pool().clone(),
                instance.to_owned(),
                Pace {
                    every,
                    ..ONE_AT_ONCE
                },
                told.clone(),
            ),
            told,
        )
    }

    async fn an_hour_goes_by(&self) {
        sqlx::query(
            "UPDATE scheduled_job_run SET slot_start = slot_start - interval '1 hour', \
                 started_at = started_at - interval '1 hour', moved_at = moved_at - interval '1 hour', \
                 ended_at = ended_at - interval '1 hour', leased_until = leased_until - interval '1 hour'",
        )
        .execute(self.database.pool())
        .await
        .unwrap();
    }

    async fn asked(&self, worker: &Forgetting, action: &str) -> jobs::Change {
        let (request_key, reason) = (Uuid::now_v7().to_string(), reason());
        let asked = Asked {
            request_key: &request_key,
            reason: &reason,
        };
        let pool = self.database.pool();
        match action {
            "RESUME" => jobs::resume(pool, worker, asked).await,
            _ => jobs::run_now(pool, worker, asked).await,
        }
        .unwrap()
        .unwrap()
    }

    async fn the_runs_began_earlier_by(&self, hours: i32) {
        sqlx::query(
            "UPDATE scheduled_job_run SET slot_start = slot_start - make_interval(hours => $1), \
                 started_at = started_at - make_interval(hours => $1)",
        )
        .bind(hours)
        .execute(self.database.pool())
        .await
        .unwrap();
    }

    async fn paused(&self, worker: &Forgetting) -> i64 {
        let until: OffsetDateTime =
            sqlx::query_scalar("SELECT clock_timestamp() + interval '1 hour'")
                .fetch_one(self.database.pool())
                .await
                .unwrap();
        let (request_key, reason) = (Uuid::now_v7().to_string(), reason());
        let asked = Asked {
            request_key: &request_key,
            reason: &reason,
        };
        jobs::pause(self.database.pool(), worker, asked, until)
            .await
            .unwrap()
            .unwrap()
            .change_id
    }
}

fn reason() -> StaffReason {
    StaffReason {
        code: "SYSTEM_FAULT",
        note: "the database is restored tonight".to_owned(),
        reference: Some("OPS-1038".to_owned()),
        staff: "operator-kim".to_owned(),
    }
}

fn instant(run: &Value, column: &str) -> OffsetDateTime {
    jaypay_common::instant::parse(run[column].as_str().unwrap()).unwrap()
}

#[test]
fn the_job_starts_five_minutes_after_each_hour() {
    assert_eq!(
        FORGETTING.every,
        Every {
            period: Duration::from_secs(60 * 60),
            offset: Duration::from_secs(5 * 60),
        }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_wakes_in_one_slot_start_one_run_and_a_third_starts_none() {
    let stack = Stack::start().await;
    stack.handled(3, 2).await;
    let ((first, _), (second, _), (third, _)) =
        (stack.worker("a"), stack.worker("b"), stack.worker("c"));
    let slot = stack.slot().await;

    let (one, other) = tokio::join!(
        jobs::look(stack.database.pool(), &first),
        jobs::look(stack.database.pool(), &second)
    );
    let mut admitted = [one.unwrap(), other.unwrap()];
    admitted.sort_by_key(|admitted| matches!(admitted, Admitted::Began(_)));
    let later = jobs::look(stack.database.pool(), &third).await.unwrap();

    assert!(
        matches!(
            admitted,
            [
                Admitted::GoesOn | Admitted::Rests,
                Admitted::Began(StartedBy::Timer)
            ]
        ),
        "{admitted:?}"
    );
    assert_eq!(later, Admitted::Rests);
    let runs = stack.runs().await;
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(instant(&runs[0], "slot_start"), slot);
    assert_eq!(runs[0]["started_by"], "TIMER");
    assert_eq!(runs[0]["result"], "DONE");
    assert_eq!(runs[0]["done"], 3);
    assert_eq!(runs[0]["slots_passed_over"], 0);
    assert!(runs[0]["lease_id"].is_null(), "{runs:?}");
    assert_eq!(stack.kept().await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slot_in_a_pause_gets_no_run_and_the_slot_after_the_pause_gets_one() {
    let stack = Stack::start().await;
    stack.handled(2, 0).await;
    let (worker, _) = stack.worker("a");
    stack.paused(&worker).await;

    let in_the_pause = jobs::look(stack.database.pool(), &worker).await.unwrap();
    let (runs_in_the_pause, kept_in_the_pause) = (stack.runs().await, stack.kept().await);
    sqlx::query("UPDATE scheduled_job SET paused_until = clock_timestamp() - interval '1 second'")
        .execute(stack.database.pool())
        .await
        .unwrap();
    let after_it = jobs::look(stack.database.pool(), &worker).await.unwrap();

    assert_eq!(in_the_pause, Admitted::Paused);
    assert!(runs_in_the_pause.is_empty(), "{runs_in_the_pause:?}");
    assert_eq!(kept_in_the_pause, 2);
    assert_eq!(after_it, Admitted::Began(StartedBy::Timer));
    assert_eq!(stack.kept().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_process_told_to_end_closes_its_run_as_stopped_and_the_run_of_the_next_slot_deletes_the_rest()
 {
    let stack = Stack::start().await;
    stack.handled(3, 1).await;
    let (worker, told_to_end) = stack.worker("a");
    assert_eq!(
        jobs::admit(stack.database.pool(), &worker).await.unwrap(),
        Admitted::Began(StartedBy::Timer)
    );
    let held = worker.take().await.unwrap().unwrap();

    let first = worker.batch(&held).await.unwrap();
    told_to_end.tell();
    let second = worker.batch(&held).await.unwrap();
    let third = worker.batch(&held).await.unwrap();

    assert_eq!(first, Batch::Forgot(1));
    assert_eq!(second, Batch::Stopped);
    assert_eq!(third, Batch::LeaseLost);
    assert_eq!(stack.kept().await, 3);
    let runs = stack.runs().await;
    assert_eq!(runs[0]["result"], "STOPPED");
    assert_eq!(runs[0]["done"], 1);
    assert!(runs[0]["stop_asked_by_change"].is_null(), "{runs:?}");
    assert!(runs[0]["lease_id"].is_null(), "{runs:?}");

    let (next, _) = stack.worker("b");
    let in_the_same_slot = jobs::look(stack.database.pool(), &next).await.unwrap();
    stack.the_runs_began_earlier_by(1).await;
    let in_the_next_slot = jobs::look(stack.database.pool(), &next).await.unwrap();

    assert_eq!(in_the_same_slot, Admitted::Rests);
    assert_eq!(in_the_next_slot, Admitted::Began(StartedBy::Timer));
    let runs = stack.runs().await;
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(runs[1]["result"], "DONE");
    assert_eq!(runs[1]["done"], 2);
    assert_eq!(runs[1]["slots_passed_over"], 0);
    assert_eq!(stack.kept().await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worker_that_lost_its_lease_deletes_nothing_more_and_the_next_wake_goes_on_with_the_same_run()
 {
    let stack = Stack::start().await;
    stack.handled(3, 0).await;
    let ((slow, _), (next, _)) = (stack.worker("a"), stack.worker("b"));
    jobs::admit(stack.database.pool(), &slow).await.unwrap();
    let held = slow.take().await.unwrap().unwrap();
    assert_eq!(slow.batch(&held).await.unwrap(), Batch::Forgot(1));

    let while_leased = jobs::look(stack.database.pool(), &next).await.unwrap();
    let kept_while_leased = stack.kept().await;
    sqlx::query(
        "UPDATE scheduled_job_run SET leased_until = clock_timestamp() - interval '1 second'",
    )
    .execute(stack.database.pool())
    .await
    .unwrap();
    let late = slow.batch(&held).await.unwrap();
    let kept_after_the_late_batch = stack.kept().await;
    let after_the_lease = jobs::look(stack.database.pool(), &next).await.unwrap();
    stack.handled(1, 0).await;
    let later_still = slow.batch(&held).await.unwrap();

    assert_eq!(while_leased, Admitted::GoesOn);
    assert_eq!(kept_while_leased, 2);
    assert_eq!(late, Batch::LeaseLost);
    assert_eq!(kept_after_the_late_batch, 2);
    assert_eq!(after_the_lease, Admitted::GoesOn);
    assert_eq!(later_still, Batch::LeaseLost);
    assert_eq!(stack.kept().await, 1);
    let runs = stack.runs().await;
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0]["run_id"], held.run_id);
    assert_eq!(runs[0]["result"], "DONE");
    assert_eq!(runs[0]["done"], 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_batch_waits_for_the_lease_of_its_run_and_deletes_in_the_transaction_that_holds_it() {
    let stack = Stack::start().await;
    stack.handled(2, 0).await;
    let (worker, _) = stack.worker("a");
    jobs::admit(stack.database.pool(), &worker).await.unwrap();
    let held = worker.take().await.unwrap().unwrap();
    let mut taking_over = stack.database.pool().begin().await.unwrap();
    sqlx::query("SELECT set_config('lock_timeout', '0', true)")
        .execute(&mut *taking_over)
        .await
        .unwrap();
    sqlx::query("UPDATE scheduled_job_run SET lease_id = $1, leased_by = 'b' WHERE run_id = $2")
        .bind(Uuid::now_v7())
        .bind(held.run_id)
        .execute(&mut *taking_over)
        .await
        .unwrap();

    let batch = tokio::spawn({
        let worker = worker.clone();
        async move { worker.batch(&held).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let kept_while_it_waits = stack.kept().await;
    taking_over.commit().await.unwrap();

    assert_eq!(kept_while_it_waits, 2);
    assert_eq!(batch.await.unwrap().unwrap(), Batch::LeaseLost);
    assert_eq!(stack.kept().await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_after_slots_without_one_runs_once_for_its_own_slot_and_records_the_slots_passed_over()
 {
    let stack = Stack::start().await;
    let (worker, _) = stack.worker("a");
    jobs::look(stack.database.pool(), &worker).await.unwrap();
    stack.the_runs_began_earlier_by(3).await;
    stack.handled(1, 0).await;
    let slot = stack.slot().await;

    let woken = jobs::look(stack.database.pool(), &worker).await.unwrap();
    let again = jobs::look(stack.database.pool(), &worker).await.unwrap();

    assert_eq!(woken, Admitted::Began(StartedBy::Timer));
    assert_eq!(again, Admitted::Rests);
    let runs = stack.runs().await;
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(instant(&runs[1], "slot_start"), slot);
    assert_eq!(runs[1]["slots_passed_over"], 2);
    assert_eq!(runs[1]["result"], "DONE");
    assert_eq!(runs[1]["done"], 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_stops_the_open_run_after_at_most_one_more_batch_and_a_resume_does_not_revive_it() {
    let stack = Stack::start().await;
    stack.handled(3, 0).await;
    let (worker, _) = stack.worker("a");
    jobs::admit(stack.database.pool(), &worker).await.unwrap();
    let held = worker.take().await.unwrap().unwrap();
    assert_eq!(worker.batch(&held).await.unwrap(), Batch::Forgot(1));
    let status = jobs::status(stack.database.pool(), &worker).await.unwrap();
    assert_eq!(status.states(), [State::Running]);
    assert_eq!(status.open_run.unwrap().leased_by.as_deref(), Some("a"));

    let pause = stack.paused(&worker).await;
    let stopping = jobs::status(stack.database.pool(), &worker).await.unwrap();
    let stopped = worker.batch(&held).await.unwrap();
    let (request_key, reason) = (Uuid::now_v7().to_string(), reason());
    let asked = Asked {
        request_key: &request_key,
        reason: &reason,
    };
    jobs::resume(stack.database.pool(), &worker, asked)
        .await
        .unwrap()
        .unwrap();
    let after_the_resume = jobs::look(stack.database.pool(), &worker).await.unwrap();

    assert_eq!(stopping.states(), [State::Paused, State::Stopping]);
    assert_eq!(stopped, Batch::Stopped);
    assert_eq!(after_the_resume, Admitted::Rests);
    assert_eq!(stack.kept().await, 2);
    let runs = stack.runs().await;
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0]["result"], "STOPPED");
    assert_eq!(runs[0]["stop_asked_by_change"], pause);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_staff_asked_for_has_no_slot_and_the_timer_starts_no_other_in_that_slot() {
    let stack = Stack::start().await;
    stack.handled(2, 0).await;
    let (worker, _) = stack.worker("a");
    let (request_key, reason) = (Uuid::now_v7().to_string(), reason());
    let asked = Asked {
        request_key: &request_key,
        reason: &reason,
    };
    let change = jobs::run_now(stack.database.pool(), &worker, asked)
        .await
        .unwrap()
        .unwrap()
        .change_id;

    let asked_for = jobs::look(stack.database.pool(), &worker).await.unwrap();
    let by_the_timer = jobs::look(stack.database.pool(), &worker).await.unwrap();

    assert_eq!(asked_for, Admitted::Began(StartedBy::Staff { change }));
    assert_eq!(by_the_timer, Admitted::Rests);
    let runs = stack.runs().await;
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0]["started_by"], "STAFF");
    assert_eq!(runs[0]["asked_by_change"], change);
    assert!(runs[0]["slot_start"].is_null(), "{runs:?}");
    assert_eq!(runs[0]["result"], "DONE");
    assert_eq!(stack.kept().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_batch_that_fails_closes_the_run_as_failed_with_the_reason_and_the_next_slot_starts_another()
 {
    let stack = Stack::start().await;
    stack.handled(1, 0).await;
    let (worker, _) = stack.worker("a");
    sqlx::query("ALTER TABLE outlast_inbox RENAME TO outlast_inbox_away")
        .execute(stack.database.pool())
        .await
        .unwrap();

    let failed = jobs::look(stack.database.pool(), &worker).await;
    sqlx::query("ALTER TABLE outlast_inbox_away RENAME TO outlast_inbox")
        .execute(stack.database.pool())
        .await
        .unwrap();
    stack.the_runs_began_earlier_by(1).await;
    let next = jobs::look(stack.database.pool(), &worker).await.unwrap();

    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(next, Admitted::Began(StartedBy::Timer));
    let runs = stack.runs().await;
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(runs[0]["result"], "FAILED");
    assert!(
        runs[0]["failure"]
            .as_str()
            .unwrap()
            .contains("outlast_inbox"),
        "{runs:?}"
    );
    assert!(runs[0]["lease_id"].is_null(), "{runs:?}");
    assert_eq!(runs[1]["result"], "DONE");
    assert_eq!(stack.kept().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_job_tells_its_last_run_that_ended_as_done_failed_or_stopped_beside_the_one_that_is_open()
 {
    let stack = Stack::start().await;
    let (worker, told_to_end) = stack.worker("a");
    let pool = stack.database.pool();
    let last = async || jobs::status(pool, &worker).await.unwrap().last_run;
    assert_eq!(last().await, None);

    stack.handled(1, 0).await;
    jobs::look(pool, &worker).await.unwrap();
    let done = last().await.unwrap();
    assert_eq!(
        (done.run_id, done.started_by.as_str(), done.result.as_str()),
        (1, "TIMER", "DONE")
    );
    assert_eq!((done.stopped, done.failure.clone()), (false, None));
    assert!(done.started_at <= done.ended_at, "{done:?}");

    stack.the_runs_began_earlier_by(1).await;
    sqlx::query("ALTER TABLE outlast_inbox RENAME TO outlast_inbox_away")
        .execute(pool)
        .await
        .unwrap();
    let failed = jobs::look(pool, &worker).await;
    sqlx::query("ALTER TABLE outlast_inbox_away RENAME TO outlast_inbox")
        .execute(pool)
        .await
        .unwrap();
    assert!(failed.is_err(), "{failed:?}");
    let failed = last().await.unwrap();
    assert_eq!((failed.run_id, failed.result.as_str()), (2, "FAILED"));
    assert!(!failed.stopped, "{failed:?}");
    assert!(
        failed.failure.as_deref().unwrap().contains("outlast_inbox"),
        "{failed:?}"
    );

    stack.the_runs_began_earlier_by(1).await;
    stack.handled(3, 0).await;
    jobs::admit(pool, &worker).await.unwrap();
    let held = worker.take().await.unwrap().unwrap();
    assert_eq!(worker.batch(&held).await.unwrap(), Batch::Forgot(1));
    let running = jobs::status(pool, &worker).await.unwrap();
    assert_eq!(running.states(), [State::Running]);
    assert_eq!(running.open_run.map(|run| run.run_id), Some(3));
    assert_eq!(
        running.last_run.map(|run| (run.run_id, run.result)),
        Some((2, "FAILED".to_owned()))
    );

    told_to_end.tell();
    assert_eq!(worker.batch(&held).await.unwrap(), Batch::Stopped);
    let stopped = jobs::status(pool, &worker).await.unwrap();
    let last = stopped.last_run.unwrap();
    assert_eq!((last.run_id, last.result.as_str()), (3, "STOPPED"));
    assert_eq!((last.stopped, last.failure), (true, None));
    assert_eq!(stopped.open_run, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slot_ten_minutes_old_without_its_run_is_overdue_until_a_run_starts_in_it() {
    let stack = Stack::start().await;
    let pool = stack.database.pool();
    let (worker, _) = stack.late_by("a", 20).await;
    let slot = worker_slot(&worker);
    jobs::look(pool, &worker).await.unwrap();
    let in_its_slot = jobs::status(pool, &worker).await.unwrap();
    stack.an_hour_goes_by().await;
    let (early, _) = stack.late_by("b", 9).await;

    let late = jobs::status(pool, &worker).await.unwrap();
    let not_yet = jobs::status(pool, &early).await.unwrap();
    let began = jobs::look(pool, &worker).await.unwrap();
    let after = jobs::status(pool, &worker).await.unwrap();

    assert_eq!(in_its_slot.overdue_slot(), None);
    assert_eq!(in_its_slot.states(), [State::Idle]);
    assert_eq!(late.overdue_slot(), Some(slot));
    assert_eq!(late.states(), [State::Overdue]);
    assert_eq!(not_yet.overdue_slot(), None);
    assert_eq!(not_yet.states(), [State::Idle]);
    assert_eq!(began, Admitted::Began(StartedBy::Timer));
    assert_eq!(after.overdue_slot(), None);
    assert_eq!(after.states(), [State::Idle]);
    assert_eq!(after.last_run.map(|run| run.run_id), Some(2));
}

fn worker_slot(worker: &Forgetting) -> OffsetDateTime {
    let period = jobs::Job::definition(worker).schedule.period;
    OffsetDateTime::from_unix_timestamp(i64::try_from(period.as_secs()).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_that_never_ran_or_is_paused_or_whose_pause_ended_in_the_slot_is_not_overdue() {
    let stack = Stack::start().await;
    let pool = stack.database.pool();
    let (worker, _) = stack.late_by("a", 20).await;
    let never_ran = jobs::status(pool, &worker).await.unwrap();
    jobs::look(pool, &worker).await.unwrap();
    stack.an_hour_goes_by().await;
    let overdue = jobs::status(pool, &worker).await.unwrap();

    stack.paused(&worker).await;
    let paused = jobs::status(pool, &worker).await.unwrap();
    let resume = stack.asked(&worker, "RESUME").await;
    let resumed = jobs::status(pool, &worker).await.unwrap();
    sqlx::query(
        "UPDATE scheduled_job_change SET changed_at = changed_at - interval '1 hour', \
             paused_until = paused_until - interval '1 hour'",
    )
    .execute(pool)
    .await
    .unwrap();
    let resumed_a_slot_ago = jobs::status(pool, &worker).await.unwrap();

    assert_eq!(never_ran.overdue_slot(), None);
    assert_eq!(never_ran.states(), [State::Idle]);
    assert_eq!(overdue.states(), [State::Overdue]);
    assert_eq!(overdue.pause_over_at, None);
    assert_eq!(paused.states(), [State::Paused]);
    assert_eq!(paused.overdue_slot(), None);
    assert_eq!(resumed.pause_over_at, Some(resume.changed_at));
    assert_eq!(resumed.overdue_slot(), None);
    assert_eq!(resumed.states(), [State::Idle]);
    assert_eq!(resumed_a_slot_ago.states(), [State::Overdue]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_that_ended_by_itself_is_over_at_its_end_and_not_at_a_later_resume_of_another_pause()
 {
    let stack = Stack::start().await;
    let pool = stack.database.pool();
    let (worker, _) = stack.late_by("a", 20).await;
    stack.paused(&worker).await;
    let until: OffsetDateTime = sqlx::query_scalar(
        "UPDATE scheduled_job_change SET changed_at = changed_at - interval '3 hours', \
             paused_until = paused_until - interval '3 hours' RETURNING paused_until",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE scheduled_job SET paused_until = paused_until - interval '3 hours'")
        .execute(pool)
        .await
        .unwrap();

    let ended_by_itself = jobs::status(pool, &worker).await.unwrap();

    assert_eq!(ended_by_itself.paused, None);
    assert_eq!(ended_by_itself.pause_over_at, Some(until));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slot_is_not_overdue_when_staff_started_a_run_in_it_or_a_run_of_before_was_taken_up_in_it()
 {
    let stack = Stack::start().await;
    let pool = stack.database.pool();
    let (worker, _) = stack.late_by("a", 20).await;
    let slot = worker_slot(&worker);
    jobs::look(pool, &worker).await.unwrap();
    stack.an_hour_goes_by().await;
    let change = stack.asked(&worker, "RUN_NOW").await.change_id;
    let asked = jobs::status(pool, &worker).await.unwrap();
    let by_staff = jobs::look(pool, &worker).await.unwrap();
    let after_staff = jobs::status(pool, &worker).await.unwrap();
    let no_timer_run = jobs::look(pool, &worker).await.unwrap();

    assert_eq!(asked.states(), [State::RunAsked, State::Overdue]);
    assert_eq!(by_staff, Admitted::Began(StartedBy::Staff { change }));
    assert_eq!(after_staff.overdue_slot(), None);
    assert_eq!(after_staff.states(), [State::Idle]);
    assert_eq!(no_timer_run, Admitted::Rests);

    stack.an_hour_goes_by().await;
    stack.handled(1, 0).await;
    jobs::admit(pool, &worker).await.unwrap();
    worker.take().await.unwrap().unwrap();
    stack.an_hour_goes_by().await;
    let died = jobs::status(pool, &worker).await.unwrap();
    let (next, _) = stack.late_by("b", 20).await;
    let taken_up = jobs::look(pool, &next).await.unwrap();
    let after = jobs::status(pool, &next).await.unwrap();

    assert_eq!(died.overdue_slot(), None);
    assert_eq!(died.states(), [State::Stalled]);
    assert_eq!(taken_up, Admitted::GoesOn);
    assert!(
        after.started_last.unwrap() < worker_slot(&next),
        "{after:?}"
    );
    assert!(slot <= worker_slot(&next));
    assert_eq!(after.overdue_slot(), None);
    assert_eq!(after.states(), [State::Idle]);
    assert_eq!(
        after.last_run.map(|run| run.result),
        Some("DONE".to_owned())
    );
}

fn ended(arguments: &[&str], database: Option<&str>) -> (bool, String) {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_money-query-service"));
    command.args(arguments).env_clear();
    if let Some(url) = database {
        command
            .env("DATABASE_URL", url)
            .env("DATABASE_PASSWORD", Uuid::now_v7().to_string());
    }
    let result = command.output().unwrap();
    let log = [result.stdout, result.stderr].concat();
    (
        result.status.success(),
        String::from_utf8_lossy(&log).into_owned(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_command_runs_the_job_once_and_ends_and_a_second_start_in_the_slot_deletes_nothing() {
    let postgres = Postgres::start().await;
    let url = postgres.url.clone();
    let once = move || {
        let url = url.clone();
        tokio::task::spawn_blocking(move || ended(&[JOB], Some(&url)))
    };

    let (first, first_log) = once().await.unwrap();
    let database = postgres.database().await;
    let stack = Stack {
        _postgres: postgres,
        database,
    };
    stack.handled(2, 1).await;
    let (second, second_log) = once().await.unwrap();
    let kept_after_the_second = stack.kept().await;
    stack.the_runs_began_earlier_by(1).await;
    let (third, third_log) = once().await.unwrap();

    assert!(first, "{first_log}");
    assert!(second, "{second_log}");
    assert!(
        second_log.contains("ran in this slot before"),
        "{second_log}"
    );
    assert_eq!(kept_after_the_second, 3);
    assert!(third, "{third_log}");
    assert_eq!(stack.kept().await, 1);
    let runs = stack.runs().await;
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(runs[1]["result"], "DONE");
    assert_eq!(runs[1]["done"], 2);
}

#[test]
fn a_command_the_service_does_not_know_stops_startup() {
    let (started, log) = ended(&["forget"], None);
    assert!(!started);
    assert!(
        log.contains("knows no command forget; it knows forget-handled-recharges"),
        "{log}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_command_that_gets_sigterm_closes_its_run_as_stopped_deletes_nothing_more_and_ends() {
    let stack = Stack::start().await;
    stack.handled(2, 0).await;
    let (worker, _) = stack.worker("a");
    jobs::admit(stack.database.pool(), &worker).await.unwrap();
    let mut holding_the_run = stack.database.pool().begin().await.unwrap();
    sqlx::query("UPDATE scheduled_job_run SET moved_at = clock_timestamp()")
        .execute(&mut *holding_the_run)
        .await
        .unwrap();

    let process = std::process::Command::new(env!("CARGO_BIN_EXE_money-query-service"))
        .arg(JOB)
        .env_clear()
        .env("DATABASE_URL", &stack._postgres.url)
        .env("DATABASE_PASSWORD", Uuid::now_v7().to_string())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut waits = false;
    for _ in 0..500 {
        waits = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_stat_activity \
                 WHERE wait_event_type = 'Lock' AND query LIKE 'UPDATE scheduled_job_run SET lease_id%')",
        )
        .fetch_one(stack.database.pool())
        .await
        .unwrap();
        if waits {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let told = std::process::Command::new("kill")
        .args(["-TERM", &process.id().to_string()])
        .status()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    holding_the_run.commit().await.unwrap();
    let result = tokio::task::spawn_blocking(move || process.wait_with_output().unwrap())
        .await
        .unwrap();

    let log = String::from_utf8_lossy(&[result.stdout, result.stderr].concat()).into_owned();
    assert!(waits, "{log}");
    assert!(told.success());
    assert!(result.status.success(), "{log}");
    assert!(log.contains("Stopped before every record"), "{log}");
    assert_eq!(stack.kept().await, 2);
    let runs = stack.runs().await;
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0]["result"], "STOPPED");
    assert_eq!(runs[0]["done"], 0);
    assert!(runs[0]["leased_by"].is_null(), "{runs:?}");
}

fn workers_of(metrics: &Metrics) -> Vec<String> {
    metrics
        .encode()
        .lines()
        .filter(|line| line.starts_with("jaypay_worker_panics"))
        .filter_map(|line| line.split("worker=\"").nth(1))
        .filter_map(|rest| rest.split('"').next())
        .map(str::to_owned)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_service_that_forgets_by_itself_starts_the_run_of_the_slot_as_a_worker_under_the_name_of_the_job()
 {
    let stack = Stack::start().await;
    stack.handled(1, 0).await;

    let here = Metrics::default();
    forget_in_the_service(&Workers::new(&here), &stack.database);
    for _ in 0..200 {
        if stack
            .runs()
            .await
            .iter()
            .any(|run| !run["result"].is_null())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    assert_eq!(workers_of(&here), [JOB]);
    assert_eq!(stack.kept().await, 0);
    let runs = stack.runs().await;
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0]["result"], "DONE");
}

#[test]
fn the_service_does_not_start_when_it_is_not_told_plainly_whether_it_forgets_by_itself() {
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_money-query-service"))
        .env_clear()
        .env("SERVICE_IDENTITY", "declared")
        .env("KAFKA_BOOTSTRAP_SERVERS", "kafka:9092")
        .env("SERVICE_MEMBERSHIP_URL", "http://membership-service:8080")
        .env("SCHEDULED_JOBS_HERE", "apart")
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&[result.stdout, result.stderr].concat()).into_owned();

    assert!(!result.status.success(), "{log}");
    assert!(
        log.contains("SCHEDULED_JOBS_HERE must be true or false"),
        "{log}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_service_answers_what_the_job_does_and_takes_a_pause_of_it_from_staff() {
    let query = support::MoneyQuery::start().await;
    let jobs_of_the_service = format!("{}/money/query/jobs", query.service);
    let asked = |staff: &'static str| {
        query
            .client()
            .post(format!("{jobs_of_the_service}/{JOB}/pause"))
            .header("x-jaypay-staff", staff)
            .json(&serde_json::json!({
                "requestKey": Uuid::now_v7().to_string(),
                "reasonCode": "SYSTEM_FAULT",
                "reason": "the database is restored tonight",
                "reference": "OPS-1038",
                "until": (OffsetDateTime::now_utc() + Duration::from_secs(3600))
                    .format(&time::format_description::well_known::Rfc3339)
                    .unwrap(),
            }))
            .send()
    };

    let listed: Value = query
        .client()
        .get(&jobs_of_the_service)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let paused = asked("admin-lee").await.unwrap();
    let status = paused.status();
    let after: Value = paused.json().await.unwrap();

    let job = &listed["jobs"][0];
    assert_eq!(listed["jobs"].as_array().map(Vec::len), Some(1), "{listed}");
    assert_eq!(
        (&job["name"], &job["periodSeconds"], &job["offsetSeconds"]),
        (
            &serde_json::json!(JOB),
            &serde_json::json!(3600),
            &serde_json::json!(300)
        ),
        "{listed}"
    );
    assert_eq!(job["states"], serde_json::json!(["IDLE"]), "{listed}");
    assert!(
        job["lastRun"].is_null() && job["overdueSlotAt"].is_null(),
        "{listed}"
    );
    assert!(job.as_object().unwrap().contains_key("lastRun"), "{listed}");
    assert_eq!(status, reqwest::StatusCode::OK, "{after}");
    assert_eq!(
        after["job"]["states"],
        serde_json::json!(["PAUSED"]),
        "{after}"
    );
    assert_eq!(after["change"]["staff"], "admin-lee", "{after}");
    assert_eq!(
        query.rows("SELECT count(*) FROM scheduled_job_run").await,
        0
    );
}
