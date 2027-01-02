use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use jaypay_common::{database::Database, metrics::Metrics};
use money_service::{
    adapter::{
        metrics::{LedgerGauges, ReconciliationMetrics},
        payout_control::corrected,
        reconciliation::PgReconciliations,
    },
    application::{Claim, Ended, Read, ReconciliationBooks, Unread},
    domain::{ControlResult, RunOutcome},
    failpoints::{FailPointRegistry, RECONCILE_BEFORE_COMMIT},
};
use sqlx::{Connection, PgConnection};

use super::{
    Batches, PRICE, StatusCode, Value,
    limits::{APPROVE, REQUEST, approve, refusal, request},
    new_member,
};
use crate::support::{Postgres, generated};

const MANY: i64 = 1_000 * PRICE;
const BUDGET: Duration = Duration::from_secs(60);
const CLEAN: Ended = Ended::Kept(RunOutcome::Completed, ControlResult::Pass);
const NO_LOCK_IS_WAITED_FOR_LONGER_THAN: Duration = Duration::from_secs(5);
const THE_RELEASE_BEFORE: i64 = 120;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    FromAKeptSum,
    FromTheWholeLedger,
}

tokio::task_local! {
    static READS: Way;
}

macro_rules! read_both_ways {
    ($($test:ident)*) => {
        mod from_a_kept_sum {
            $(
                #[tokio::test(flavor = "multi_thread")]
                async fn $test() {
                    super::READS
                        .scope(super::Way::FromAKeptSum, super::$test())
                        .await
                }
            )*
        }

        mod from_the_whole_ledger {
            $(
                #[tokio::test(flavor = "multi_thread")]
                async fn $test() {
                    super::READS
                        .scope(super::Way::FromTheWholeLedger, super::$test())
                        .await
                }
            )*
        }
    };
}

read_both_ways! {
    what_is_granted_between_the_snapshot_and_the_end_of_a_reading_is_carried_into_the_round_it_opens
    of_two_readings_that_overlap_the_one_that_ends_first_opens_the_round_and_the_other_opens_none
    two_readings_of_the_same_usage_that_end_at_once_open_one_round
    a_reading_during_which_the_control_changed_is_kept_and_opens_no_round_and_the_next_one_does
    under_a_stop_of_every_payout_clean_readings_open_no_round_and_the_limits_are_approved
    a_reading_that_saw_no_usage_opens_no_round
    a_reading_opens_no_round_while_no_limit_of_the_total_is_kept
    the_amount_of_a_round_does_not_go_down_when_the_bank_refuses_what_was_granted_in_it
    a_reading_that_failed_timed_out_or_was_left_running_opens_no_block_and_the_next_one_pays
    a_process_that_dies_before_the_commit_of_its_reading_moves_neither_the_round_nor_its_run
    a_hold_that_0_23_0_wrote_refuses_no_grant_and_ends_when_a_reading_opens_the_round
    a_hold_that_0_23_0_wrote_under_a_stop_of_every_payout_stays_until_a_round_opens
    a_round_that_0_23_0_opened_meanwhile_is_not_opened_again_by_the_reading_that_saw_the_one_before
    the_ends_of_readings_grants_changes_of_the_limits_stops_and_lifts_at_once_never_deadlock
}

struct Reader {
    store: PgReconciliations,
    reads: Way,
    _database: Database,
}

impl Reader {
    async fn of(batches: &Batches) -> Self {
        Self::with(batches, Arc::default()).await
    }

    async fn with(batches: &Batches, failpoints: Arc<FailPointRegistry>) -> Self {
        let database = batches.money.postgres.database().await;
        let metrics = Metrics::default();
        let store = PgReconciliations::new(
            database.pool().clone(),
            database.pool().clone(),
            &new_member(),
            LedgerGauges::new(&metrics),
            ReconciliationMetrics::new(&metrics),
            crate::support::business_zone(),
        )
        .with_failpoints(failpoints);
        let reads = READS.get();
        batches.a_kept_sum_is_written().await;
        if reads == Way::FromTheWholeLedger {
            batches.no_kept_sum_serves().await;
        }
        Self {
            store,
            reads,
            _database: database,
        }
    }

    async fn snapshot(&self) -> (Claim, Read) {
        let claim = self.store.start(BUDGET).await.unwrap();
        let read = self.store.read(&claim).await.unwrap();
        let from_a_sum = read.sum.as_ref().is_some_and(|sum| sum.used.is_some());
        assert_eq!(from_a_sum, self.reads == Way::FromAKeptSum);
        (claim, read)
    }

    async fn reads_clean(&self) -> i64 {
        let (claim, read) = self.snapshot().await;
        assert_eq!(self.store.finish(&claim, &read).await.unwrap(), CLEAN);
        claim.run_id
    }
}

impl Batches {
    async fn batch(&self, amount: i64) -> Value {
        let merchant = new_member();
        self.recorded(&merchant, amount).await;
        self.made(&merchant).await
    }

    async fn a_kept_sum_is_written(&self) {
        let until = Instant::now() + BUDGET;
        while self.total("SELECT count(*) FROM ledger_kept_sum").await == 0 {
            assert!(Instant::now() < until, "no kept sum was written");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn no_kept_sum_serves(&self) {
        sqlx::query(
            "UPDATE ledger_kept_sum SET algorithm_version = algorithm_version + 1
             WHERE root_kept_sum_id IS NULL",
        )
        .execute(self.money.owner.pool())
        .await
        .unwrap();
    }

    async fn round_of(&self, run_id: i64) -> (String, Option<i64>, Option<i64>) {
        sqlx::query_as(
            "SELECT outcome, payout_round_id, payout_round_carried
             FROM ledger_reconciliation_run WHERE run_id = $1",
        )
        .bind(run_id)
        .fetch_one(self.money.database.pool())
        .await
        .unwrap()
    }

    async fn open_blocks(&self) -> i64 {
        self.total("SELECT count(*) FROM payout_block WHERE closed_at IS NULL")
            .await
    }

    async fn hold_of_0_23_0(&self) -> Option<i64> {
        sqlx::query_scalar("SELECT deciding_run_id FROM payout_control")
            .fetch_one(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn a_scheduled_reading_left_running(&self, past_its_deadline: bool) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO ledger_reconciliation_run
                 (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at)
             SELECT 'SCHEDULED', date_trunc('minute', clock_timestamp()), algorithm_version,
                 'of-0-23-0', 'RUNNING', clock_timestamp() - interval '2 minutes',
                 clock_timestamp() + CASE WHEN $1 THEN - interval '1 minute' ELSE interval '5 minutes' END
             FROM payout_control RETURNING run_id",
        )
        .bind(past_its_deadline)
        .fetch_one(self.money.owner.pool())
        .await
        .unwrap()
    }

    async fn held_as_0_23_0_holds(&self) -> i64 {
        let run_id = self.a_scheduled_reading_left_running(false).await;
        sqlx::query(
            "UPDATE payout_control SET revision = revision + 1, deciding_run_id = $1,
                 deciding_incarnation = incarnation, deciding_revision = revision + 1",
        )
        .bind(run_id)
        .execute(self.money.owner.pool())
        .await
        .unwrap();
        run_id
    }

    async fn two_logins(&self) -> (PgConnection, PgConnection) {
        self.money
            .execute(&format!(
                "CREATE ROLE maker LOGIN;
                 CREATE ROLE checker LOGIN;
                 GRANT CONNECT ON DATABASE money TO maker, checker;
                 GRANT USAGE ON SCHEMA public TO maker, checker;
                 GRANT EXECUTE ON FUNCTION {REQUEST} TO maker;
                 GRANT EXECUTE ON FUNCTION {APPROVE} TO maker, checker"
            ))
            .await;
        let postgres = &self.money.postgres;
        (
            PgConnection::connect(&postgres.url_of("maker"))
                .await
                .unwrap(),
            PgConnection::connect(&postgres.url_of("checker"))
                .await
                .unwrap(),
        )
    }
}

async fn agreed(
    (maker, checker): &mut (PgConnection, PgConnection),
    limits: &[i64],
) -> Result<Value, sqlx::Error> {
    let key = generated(32);
    request(maker, &key, ("TOTAL", None), limits).await?;
    approve(checker, &key).await
}

async fn what_is_granted_between_the_snapshot_and_the_end_of_a_reading_is_carried_into_the_round_it_opens()
 {
    let batches = Batches::with_limits(3 * PRICE, MANY, MANY).await;
    let (before, meanwhile, one_won_over, the_rest) = (
        batches.batch(PRICE).await,
        batches.batch(PRICE).await,
        batches.batch(2 * PRICE + 1).await,
        batches.batch(2 * PRICE).await,
    );
    batches.granted(&before).await;
    let reader = Reader::of(&batches).await;
    let control = batches.control().await;

    let (claim, read) = reader.snapshot().await;
    batches.granted(&meanwhile).await;
    assert_eq!(batches.usage().await, (1, 2 * PRICE, 2 * PRICE));
    assert_eq!(reader.store.finish(&claim, &read).await.unwrap(), CLEAN);

    assert_eq!(batches.usage().await, (2, PRICE, 2 * PRICE));
    assert_eq!(
        batches.round_of(claim.run_id).await,
        ("COMPLETED".to_owned(), Some(2), Some(PRICE))
    );
    assert_eq!(batches.control().await, control);
    let (status, refused) = batches.dispatch(&one_won_over).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    batches.granted(&the_rest).await;
    assert_eq!(batches.usage().await, (2, 3 * PRICE, 4 * PRICE));
}

async fn of_two_readings_that_overlap_the_one_that_ends_first_opens_the_round_and_the_other_opens_none()
 {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (first, second, third) = (
        batches.batch(PRICE).await,
        batches.batch(PRICE).await,
        batches.batch(PRICE).await,
    );
    let (early, late) = (Reader::of(&batches).await, Reader::of(&batches).await);
    batches.granted(&first).await;

    let began_early = early.snapshot().await;
    batches.granted(&second).await;
    let began_late = late.snapshot().await;
    assert_eq!(
        late.store
            .finish(&began_late.0, &began_late.1)
            .await
            .unwrap(),
        CLEAN
    );
    batches.granted(&third).await;
    assert_eq!(batches.usage().await, (2, PRICE, 3 * PRICE));
    assert_eq!(
        early
            .store
            .finish(&began_early.0, &began_early.1)
            .await
            .unwrap(),
        CLEAN
    );

    assert_eq!(batches.usage().await, (2, PRICE, 3 * PRICE));
    assert_eq!(
        batches.round_of(began_late.0.run_id).await,
        ("COMPLETED".to_owned(), Some(2), Some(0))
    );
    assert_eq!(
        batches.round_of(began_early.0.run_id).await,
        ("COMPLETED".to_owned(), None, None)
    );
}

async fn two_readings_of_the_same_usage_that_end_at_once_open_one_round() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (before, meanwhile) = (batches.batch(PRICE).await, batches.batch(PRICE).await);
    batches.granted(&before).await;
    let (one, other) = (Reader::of(&batches).await, Reader::of(&batches).await);
    let (began_one, began_other) = (one.snapshot().await, other.snapshot().await);
    batches.granted(&meanwhile).await;

    let (ended_one, ended_other) = tokio::join!(
        one.store.finish(&began_one.0, &began_one.1),
        other.store.finish(&began_other.0, &began_other.1)
    );

    assert_eq!((ended_one.unwrap(), ended_other.unwrap()), (CLEAN, CLEAN));
    assert_eq!(batches.usage().await, (2, PRICE, 2 * PRICE));
    let mut opened = [
        batches.round_of(began_one.0.run_id).await,
        batches.round_of(began_other.0.run_id).await,
    ];
    opened.sort();
    assert_eq!(
        opened,
        [
            ("COMPLETED".to_owned(), None, None),
            ("COMPLETED".to_owned(), Some(2), Some(PRICE)),
        ]
    );
}

async fn a_reading_during_which_the_control_changed_is_kept_and_opens_no_round_and_the_next_one_does()
 {
    for change in ["stop", "stop and lift", "correction"] {
        let batches = Batches::with_limits(MANY, MANY, MANY).await;
        let before = batches.batch(PRICE).await;
        batches.granted(&before).await;
        let reader = Reader::of(&batches).await;

        let (claim, read) = reader.snapshot().await;
        match change {
            "stop" => batches.stop().await,
            "stop and lift" => {
                batches.stop().await;
                batches.lift().await;
            }
            _ => {
                let mut correction = batches.money.database.pool().begin().await.unwrap();
                corrected(&mut correction).await.unwrap();
                correction.commit().await.unwrap();
            }
        }
        assert_eq!(
            reader.store.finish(&claim, &read).await.unwrap(),
            CLEAN,
            "{change}"
        );

        assert_eq!(batches.usage().await, (1, PRICE, PRICE), "{change}");
        assert_eq!(
            batches.round_of(claim.run_id).await,
            ("COMPLETED".to_owned(), None, None),
            "{change}"
        );
        if change == "stop" {
            batches.lift().await;
        }
        let next = reader.reads_clean().await;
        assert_eq!(batches.usage().await, (2, 0, PRICE), "{change}");
        assert_eq!(
            batches.round_of(next).await,
            ("COMPLETED".to_owned(), Some(2), Some(0)),
            "{change}"
        );
    }
}

async fn under_a_stop_of_every_payout_clean_readings_open_no_round_and_the_limits_are_approved() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let before = batches.batch(PRICE).await;
    batches.granted(&before).await;
    let mut logins = batches.two_logins().await;
    let reader = Reader::of(&batches).await;
    batches.stop().await;
    let stopped = batches.control().await;

    for _ in 0..3 {
        let run = reader.reads_clean().await;
        assert_eq!(
            batches.round_of(run).await,
            ("COMPLETED".to_owned(), None, None)
        );
    }
    let read_three_times = batches.control().await;
    let approved = agreed(&mut logins, &[2 * MANY, 2 * MANY]).await;

    assert_eq!(read_three_times, stopped);
    assert!(approved.is_ok(), "{approved:?}");
    assert_eq!(batches.usage().await, (1, PRICE, PRICE));
    batches.lift().await;
    reader.reads_clean().await;
    assert_eq!(batches.usage().await, (2, 0, PRICE));
    batches.stop().await;
    let approved = agreed(&mut logins, &[3 * MANY, 3 * MANY]).await;
    assert!(approved.is_ok(), "{approved:?}");
}

async fn a_reading_that_saw_no_usage_opens_no_round() {
    let batches = Batches::start().await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    let reader = Reader::of(&batches).await;

    let (claim, read) = reader.snapshot().await;
    batches.limits(MANY, MANY, MANY).await;
    let after = batches.made(&merchant).await;
    batches.granted(&after).await;
    assert_eq!(reader.store.finish(&claim, &read).await.unwrap(), CLEAN);

    assert_eq!(batches.usage().await, (1, PRICE, PRICE));
    assert_eq!(
        batches.round_of(claim.run_id).await,
        ("COMPLETED".to_owned(), None, None)
    );
}

async fn a_reading_opens_no_round_while_no_limit_of_the_total_is_kept() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    batches.batch(PRICE).await;
    batches
        .money
        .execute("DELETE FROM payout_total_limit")
        .await;
    let reader = Reader::of(&batches).await;

    let run = reader.reads_clean().await;

    assert_eq!(batches.usage().await, (1, 0, 0));
    assert_eq!(
        batches.round_of(run).await,
        ("COMPLETED".to_owned(), None, None)
    );
}

async fn the_amount_of_a_round_does_not_go_down_when_the_bank_refuses_what_was_granted_in_it() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let granted = batches.batch(PRICE).await;
    let reader = Reader::of(&batches).await;
    reader.reads_clean().await;
    assert_eq!(batches.usage().await, (2, 0, 0));
    batches.granted(&granted).await;
    assert_eq!(batches.usage().await, (2, PRICE, PRICE));

    assert_eq!(batches.tell(&granted, "REFUSAL", 71).await, StatusCode::OK);
    batches.post_the_payments().await;

    assert_eq!(batches.usage().await, (2, PRICE, 0));
}

async fn a_reading_that_failed_timed_out_or_was_left_running_opens_no_block_and_the_next_one_pays()
{
    let batches = Batches::with_limits(PRICE, MANY, MANY).await;
    let (first, second) = (batches.batch(PRICE).await, batches.batch(PRICE).await);
    batches.granted(&first).await;
    let reader = Reader::of(&batches).await;
    let control = batches.control().await;

    for unread in [
        Unread::Failed("The ledger was not read".to_owned()),
        Unread::TimedOut("The ledger was not read in time".to_owned()),
    ] {
        let claim = reader.store.start(BUDGET).await.unwrap();
        reader.store.not_read(&claim, &unread).await.unwrap();
    }
    let (left, _) = reader.snapshot().await;
    let scheduled = batches.a_scheduled_reading_left_running(true).await;

    assert_eq!(batches.round_of(left.run_id).await.0, "RUNNING");
    assert_eq!(batches.round_of(scheduled).await.0, "RUNNING");
    assert_eq!(batches.open_blocks().await, 0);
    assert_eq!(batches.control().await, control);
    let (status, full) = batches.dispatch(&second).await;
    assert_eq!(status, StatusCode::CONFLICT, "{full}");
    batches.granted(&first).await;
    reader.reads_clean().await;
    batches.granted(&second).await;
    assert_eq!(batches.usage().await, (2, PRICE, 2 * PRICE));
    assert_eq!(batches.open_blocks().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scheduled_reading_left_running_past_its_deadline_refuses_no_grant() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (open, fresh) = (batches.batch(PRICE).await, batches.batch(PRICE).await);
    batches.granted(&open).await;

    let left = batches.a_scheduled_reading_left_running(true).await;

    batches.granted(&open).await;
    batches.granted(&fresh).await;
    assert_eq!(batches.round_of(left).await.0, "RUNNING");
    assert_eq!(batches.usage().await, (1, 2 * PRICE, 2 * PRICE));
}

async fn a_process_that_dies_before_the_commit_of_its_reading_moves_neither_the_round_nor_its_run()
{
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (before, after) = (batches.batch(PRICE).await, batches.batch(PRICE).await);
    batches.granted(&before).await;
    let failpoints = Arc::new(FailPointRegistry::default());
    fail_parallel::cfg(failpoints.clone(), RECONCILE_BEFORE_COMMIT, "panic").unwrap();
    let dying = Reader::with(&batches, failpoints).await;
    let (claim, read) = dying.snapshot().await;
    let run_id = claim.run_id;

    let died = tokio::spawn(async move { dying.store.finish(&claim, &read).await }).await;

    assert!(died.unwrap_err().is_panic());
    assert_eq!(batches.usage().await, (1, PRICE, PRICE));
    assert_eq!(
        batches.round_of(run_id).await,
        ("RUNNING".to_owned(), None, None)
    );
    assert_eq!(batches.open_blocks().await, 0);
    batches.granted(&after).await;
    let next = Reader::of(&batches).await.reads_clean().await;
    assert_eq!(batches.usage().await, (2, 0, 2 * PRICE));
    assert_eq!(
        batches.round_of(next).await,
        ("COMPLETED".to_owned(), Some(2), Some(0))
    );
}

async fn a_hold_that_0_23_0_wrote_refuses_no_grant_and_ends_when_a_reading_opens_the_round() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (open, fresh) = (batches.batch(PRICE).await, batches.batch(PRICE).await);
    batches.granted(&open).await;
    let mut logins = batches.two_logins().await;

    let holder = batches.held_as_0_23_0_holds().await;

    batches.granted(&open).await;
    batches.granted(&fresh).await;
    assert_eq!(batches.hold_of_0_23_0().await, Some(holder));
    let run = Reader::of(&batches).await.reads_clean().await;
    assert_eq!(batches.hold_of_0_23_0().await, None);
    assert_eq!(batches.usage().await, (2, 0, 2 * PRICE));
    assert_eq!(
        batches.round_of(run).await,
        ("COMPLETED".to_owned(), Some(2), Some(0))
    );
    batches.stop().await;
    let approved = agreed(&mut logins, &[2 * MANY, 2 * MANY]).await;
    assert!(approved.is_ok(), "{approved:?}");
}

async fn a_hold_that_0_23_0_wrote_under_a_stop_of_every_payout_stays_until_a_round_opens() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    batches.batch(PRICE).await;
    let mut logins = batches.two_logins().await;
    let reader = Reader::of(&batches).await;
    let holder = batches.held_as_0_23_0_holds().await;
    batches.stop().await;

    reader.reads_clean().await;
    let under_the_hold = agreed(&mut logins, &[2 * MANY, 2 * MANY]).await;

    assert_eq!(batches.hold_of_0_23_0().await, Some(holder));
    assert!(refusal(under_the_hold).contains("no deciding run"));
    batches.lift().await;
    reader.reads_clean().await;
    batches.stop().await;
    assert_eq!(batches.hold_of_0_23_0().await, None);
    let approved = agreed(&mut logins, &[2 * MANY, 2 * MANY]).await;
    assert!(approved.is_ok(), "{approved:?}");
}

async fn a_round_that_0_23_0_opened_meanwhile_is_not_opened_again_by_the_reading_that_saw_the_one_before()
 {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let before = batches.batch(PRICE).await;
    batches.granted(&before).await;
    let reader = Reader::of(&batches).await;

    let (claim, read) = reader.snapshot().await;
    batches
        .money
        .execute("UPDATE payout_usage SET round_id = round_id + 1, round_amount = 0")
        .await;
    assert_eq!(reader.store.finish(&claim, &read).await.unwrap(), CLEAN);

    assert_eq!(batches.usage().await, (2, 0, PRICE));
    assert_eq!(
        batches.round_of(claim.run_id).await,
        ("COMPLETED".to_owned(), None, None)
    );
}

async fn the_ends_of_readings_grants_changes_of_the_limits_stops_and_lifts_at_once_never_deadlock()
{
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let mut logins = batches.two_logins().await;
    let mut asked = Vec::new();
    for _ in 0..6 {
        asked.push(batches.batch(PRICE).await);
    }
    let (one, other) = (Reader::of(&batches).await, Reader::of(&batches).await);
    let within = |began: Instant, what: &str| {
        let took = began.elapsed();
        assert!(took < NO_LOCK_IS_WAITED_FOR_LONGER_THAN, "{what} {took:?}");
    };
    let reading = async |reader: &Reader| {
        let mut opened = 0;
        for _ in 0..15 {
            let (claim, read) = reader.snapshot().await;
            let began = Instant::now();
            let ended = reader.store.finish(&claim, &read).await.unwrap();
            within(began, "the end of a reading");
            assert_eq!(ended, CLEAN);
            opened += i64::from(batches.round_of(claim.run_id).await.1.is_some());
        }
        opened
    };
    let granting = async |mine: &[Value]| {
        for _ in 0..10 {
            for batch in mine {
                let began = Instant::now();
                let (status, answer) = batches.dispatch(batch).await;
                within(began, "a grant");
                assert!(
                    [StatusCode::OK, StatusCode::CONFLICT].contains(&status),
                    "{status} {answer}"
                );
            }
        }
    };
    let changing = async {
        let mut approved = 0;
        for round in 0..10_i64 {
            batches.stop().await;
            let began = Instant::now();
            approved += i64::from(
                agreed(&mut logins, &[MANY - round, MANY - round])
                    .await
                    .is_ok(),
            );
            within(began, "a change of the limits");
            batches.lift().await;
        }
        approved
    };

    let (opened_by_one, opened_by_other, (), (), approved) = tokio::join!(
        reading(&one),
        reading(&other),
        granting(&asked[..3]),
        granting(&asked[3..]),
        changing
    );

    let deadlocks = batches
        .total("SELECT deadlocks FROM pg_stat_database WHERE datname = current_database()")
        .await;
    assert_eq!(deadlocks, 0);
    assert!(approved > 0, "no change of the limits was approved");
    let (round, amount, unresolved) = batches.usage().await;
    assert_eq!(round, 1 + opened_by_one + opened_by_other);
    assert_eq!(
        batches
            .total("SELECT coalesce(max(payout_round_id), 1) FROM ledger_reconciliation_run")
            .await,
        round
    );
    assert!(amount <= unresolved, "{amount} {unresolved}");
    assert_eq!(
        batches
            .total("SELECT coalesce(sum(amount), 0)::bigint FROM payout_batch_reservation")
            .await,
        unresolved
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_that_0_23_0_left_under_a_hold_is_upgraded_without_it() {
    let postgres = Postgres::start_unmigrated().await;
    let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_RELEASE_BEFORE, &mut owner)
        .await
        .unwrap();
    sqlx::raw_sql(
        "UPDATE payout_control SET enforced_since = clock_timestamp();
         INSERT INTO ledger_reconciliation_run
             (reason, slot, algorithm_version, instance, outcome, result, ended_at, failure,
              started_at, deadline_at)
         SELECT 'SCHEDULED', date_trunc('minute', clock_timestamp()), algorithm_version, 'of-0-23-0',
             'FAILED', 'INCOMPLETE', clock_timestamp(), 'The ledger was not read',
             clock_timestamp() - interval '2 minutes', clock_timestamp() - interval '1 minute'
         FROM payout_control;
         UPDATE payout_control SET revision = revision + 1, deciding_incarnation = incarnation,
             deciding_revision = revision + 1,
             deciding_run_id = (SELECT max(run_id) FROM ledger_reconciliation_run)",
    )
    .execute(&mut owner)
    .await
    .unwrap();

    postgres.migrations().run(&mut owner).await.unwrap();

    let held: (Option<i64>, Option<uuid::Uuid>, Option<i64>) = sqlx::query_as(
        "SELECT deciding_run_id, deciding_incarnation, deciding_revision FROM payout_control",
    )
    .fetch_one(&mut owner)
    .await
    .unwrap();
    assert_eq!(held, (None, None, None));
    let validated: Vec<(String, bool)> = sqlx::query_as(
        "SELECT conname::text, convalidated FROM pg_constraint
         WHERE conrelid = 'ledger_reconciliation_run'::regclass
           AND conname IN ('payout_round_follows_a_clean_pass', 'payout_round_carried_is_of_a_round')
         ORDER BY conname",
    )
    .fetch_all(&mut owner)
    .await
    .unwrap();
    assert_eq!(
        validated,
        [
            ("payout_round_carried_is_of_a_round".to_owned(), true),
            ("payout_round_follows_a_clean_pass".to_owned(), true),
        ]
    );
}
