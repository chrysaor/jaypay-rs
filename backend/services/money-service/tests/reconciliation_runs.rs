mod support;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use jaypay_common::{database::Database, http_client::Url, metrics::Metrics, staff::StaffReason};
use money_service::{
    Reconciliations, Settings,
    adapter::{
        payout_control::{
            LedgerLift, LiftAsked, corrected, gate_until_the_commit, ledger_lift_asked,
        },
        web::{payout_ledger_lift_routes, reconciliation_routes},
    },
    application::{
        Asked, AskedReads, Caller, Claim, Ended, Freshness, Pace, Read, ReadRefused,
        ReconciliationBooks, ReconciliationTiming, Unread,
    },
    domain::{
        ControlResult, LiftOf, PayoutBlockedBy, PayoutGate, RECONCILIATION_ALGORITHM, RunOutcome,
        RunScope,
    },
    failpoints::{
        FailPointRegistry, RECONCILE_AFTER_CLAIM, RECONCILE_AFTER_READ, RECONCILE_BEFORE_COMMIT,
    },
};
use reqwest::StatusCode;
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use support::{
    APPROVAL_WAITS_AT_MOST, ASKED_AT_ONCE, Money, NOWHERE, Postgres, TEST_TIMEOUT,
    WarningsOnFailure, asked,
    ended_process::{
        Boundary, COMMITS_WITHIN, DATABASE_OF_THE_PROCESS, Paused, Process, once_or_never,
        replying_as_the_process, serves_until_it_is_killed,
    },
    new_request_id, owner_tiers, serve,
};
use tokio::time::{sleep, timeout};

const AN_HOUR: Duration = Duration::from_secs(60 * 60);
const RECONCILIATION_CONNECTIONS: &str = "SELECT count(*) FROM pg_stat_activity \
    WHERE application_name = 'money-service-reconciliation' AND state <> 'idle'";
const OPEN_RECONCILIATION_TRANSACTIONS: &str = "SELECT count(*) FROM pg_stat_activity \
    WHERE application_name = 'money-service-reconciliation' AND state LIKE 'idle in transaction%'";

const READS_WAITING_ON_A_LOCK: &str = "SELECT count(*) FROM pg_stat_activity \
    WHERE application_name = 'money-service-reconciliation' AND wait_event_type = 'Lock'";

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(15)
}

fn spaced(spacing: Duration, callers: usize) -> ReconciliationTiming {
    ReconciliationTiming {
        asked: AskedReads {
            spacing,
            callers,
            ..ASKED_AT_ONCE
        },
        ..timing(Duration::from_secs(5))
    }
}

fn timing(budget: Duration) -> ReconciliationTiming {
    ReconciliationTiming {
        every: AN_HOUR,
        scheduled_budget: budget,
        on_demand_budget: budget,
        abandoned_after: Duration::from_millis(200),
        asked: ASKED_AT_ONCE,
    }
}

fn settings(failpoints: Arc<FailPointRegistry>) -> Settings {
    Settings {
        business_zone: crate::support::business_zone(),
        membership: Url::parse(NOWHERE).unwrap(),
        banking: Url::parse(NOWHERE).unwrap(),
        request_timeout: TEST_TIMEOUT,
        tiers: owner_tiers(),
        approval_waits_at_most: APPROVAL_WAITS_AT_MOST,
        holds_open: true,
        compares_bank_balances: true,
        failpoints,
    }
}

struct Bare {
    _warnings: WarningsOnFailure,
    postgres: Postgres,
    database: Database,
}

const AT_ITS_BIRTH: i64 = 2;

impl Bare {
    async fn start() -> Self {
        Self::on(Postgres::start).await
    }

    async fn used_before_the_handover() -> Self {
        Self::on(Postgres::start_used_before_the_handover).await
    }

    async fn on<Started: Future<Output = Postgres>>(start: fn() -> Started) -> Self {
        let warnings = WarningsOnFailure::default();
        let postgres = start().await;
        let database = postgres.database().await;
        Self {
            _warnings: warnings,
            postgres,
            database,
        }
    }

    fn instance(&self, name: &str, timing: ReconciliationTiming) -> Arc<Reconciliations> {
        self.instance_measured(name, timing, &Metrics::default(), Arc::default())
    }

    fn instance_measured(
        &self,
        name: &str,
        timing: ReconciliationTiming,
        metrics: &Metrics,
        failpoints: Arc<FailPointRegistry>,
    ) -> Arc<Reconciliations> {
        Arc::new(money_service::reconciliations(
            &self.database,
            &settings(failpoints),
            metrics,
            name,
            2,
            timing,
        ))
    }

    async fn scalar(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn run(&self, run_id: i64) -> (String, Option<String>) {
        sqlx::query_as("SELECT outcome, result FROM ledger_reconciliation_run WHERE run_id = $1")
            .bind(run_id)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn overdue(&self, run_id: i64) {
        sqlx::query(
            "UPDATE ledger_reconciliation_run SET started_at = clock_timestamp() - interval '2 seconds', \
             deadline_at = clock_timestamp() - interval '1 second' WHERE run_id = $1",
        )
        .bind(run_id)
        .execute(self.database.pool())
        .await
        .unwrap();
    }

    async fn run_of(&self, instance: &str) -> i64 {
        sqlx::query_scalar("SELECT run_id FROM ledger_reconciliation_run WHERE instance = $1")
            .bind(instance)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn away_from_the_end_of_a_minute(&self) {
        let second: f64 =
            sqlx::query_scalar("SELECT extract(second FROM clock_timestamp())::float8")
                .fetch_one(self.database.pool())
                .await
                .unwrap();
        if second > 50.0 {
            sleep(Duration::from_secs_f64(61.0 - second)).await;
        }
    }

    async fn a_read_waits_on_the_ledger(&self) {
        let waiting_until = Instant::now() + Duration::from_secs(5);
        while self.scalar(READS_WAITING_ON_A_LOCK).await == 0 {
            assert!(
                Instant::now() < waiting_until,
                "no read waits on the ledger"
            );
            sleep(Duration::from_millis(20)).await;
        }
    }

    async fn runs_asked(&self) -> i64 {
        self.scalar("SELECT count(*) FROM ledger_reconciliation_run WHERE reason = 'ON_DEMAND'")
            .await
    }

    async fn lock_the_ledger(&self) -> PgConnection {
        let mut locker = PgConnection::connect(&self.postgres.owner_url)
            .await
            .unwrap();
        sqlx::raw_sql("BEGIN; LOCK TABLE ledger_line IN ACCESS EXCLUSIVE MODE")
            .execute(&mut locker)
            .await
            .unwrap();
        locker
    }
}

fn value(text: &str, series: &str) -> Option<f64> {
    text.lines()
        .find_map(|line| line.strip_prefix(&format!("{series} ")))
        .map(|value| value.parse().unwrap())
}

async fn get(address: std::net::SocketAddr, path: &str) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .get(format!("http://{address}{path}"))
        .header("x-jaypay-service", "payment-service")
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
}

#[test]
fn the_ledger_is_read_on_the_schedule_every_half_hour_and_its_gauges_are_counted_each_minute() {
    assert_eq!(
        money_service::RECONCILIATION_TIMING.every,
        Duration::from_secs(1800)
    );
    assert_eq!(
        money_service::RECOUNT_RECONCILIATIONS_EVERY,
        Duration::from_secs(60)
    );
    assert_eq!(
        money_service::until_the_next_slot(
            money_service::RECONCILIATION_TIMING.every,
            Duration::from_secs(1800 * 1000 + 1)
        ),
        Duration::from_secs(1799 + 5)
    );
}

#[test]
fn the_worker_wakes_a_little_after_the_start_of_the_next_minute() {
    let minute = Duration::from_secs(60);

    assert_eq!(
        money_service::until_the_next_slot(minute, Duration::from_secs(60 * 1000 + 59)),
        Duration::from_secs(1 + 5)
    );
    assert_eq!(
        money_service::until_the_next_slot(minute, Duration::from_secs(60 * 1000)),
        Duration::from_secs(60 + 5)
    );
    assert_eq!(
        money_service::until_the_next_slot(Duration::from_millis(200), Duration::from_millis(1050)),
        Duration::from_millis(150 + 20)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_ends_when_the_clock_of_the_database_stepped_back_since_it_started() {
    let bare = Bare::start().await;
    let reader = bare.instance("reader", timing(Duration::from_secs(5)));
    let read_one = reader.store().start(Duration::from_secs(5)).await.unwrap();
    let left_unread = reader.store().start(Duration::from_secs(5)).await.unwrap();
    let read = reader.store().read(&read_one).await.unwrap();
    sqlx::query(
        "UPDATE ledger_reconciliation_run SET started_at = clock_timestamp() + interval '2 seconds', \
         deadline_at = clock_timestamp() + interval '5 seconds'",
    )
    .execute(bare.postgres.owner().await.pool())
    .await
    .unwrap();

    let kept = reader.store().finish(&read_one, &read).await.unwrap();
    let not_kept = reader
        .store()
        .not_read(&left_unread, &Unread::Failed("The read failed".to_owned()))
        .await
        .unwrap();

    assert!(
        matches!(kept, Ended::Kept(RunOutcome::Completed, _)),
        "{kept:?}"
    );
    assert_eq!(
        not_kept,
        Ended::Kept(RunOutcome::Failed, ControlResult::Incomplete)
    );
    let unended: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ledger_reconciliation_run WHERE ended_at IS NULL OR ended_at < started_at",
    )
    .fetch_one(bare.database.pool())
    .await
    .unwrap();
    assert_eq!(unended, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_keep_one_run_for_a_slot() {
    let bare = Bare::start().await;
    let first = bare.instance("first", timing(Duration::from_secs(5)));
    let second = bare.instance("second", timing(Duration::from_secs(5)));

    let (one, other) = tokio::join!(first.run_slot(), second.run_slot());
    let mut ran = [one.unwrap(), other.unwrap()];
    ran.sort_by_key(Option::is_none);

    assert_eq!(
        ran,
        [
            Some(Ended::Kept(
                RunOutcome::Completed,
                ControlResult::NotApplicable
            )),
            None,
        ]
    );
    assert_eq!(
        bare.scalar("SELECT count(*) FROM ledger_reconciliation_run WHERE reason = 'SCHEDULED'")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn readers_at_once_share_one_read_and_use_at_most_two_connections() {
    let bare = Bare::start().await;
    let reconciliations = bare.instance("reader", timing(Duration::from_secs(5)));
    let address = serve(reconciliation_routes(reconciliations.clone())).await;
    let locker = bare.lock_the_ledger().await;

    let readers: Vec<_> = (0..10)
        .map(|_| tokio::spawn(get(address, "/ledger/reconciliation")))
        .collect();
    let waiting_until = Instant::now() + Duration::from_secs(3);
    while bare
        .scalar("SELECT count(*) FROM ledger_reconciliation_run WHERE reason = 'ON_DEMAND'")
        .await
        == 0
        && Instant::now() < waiting_until
    {
        sleep(Duration::from_millis(20)).await;
    }
    let slot = tokio::spawn({
        let reconciliations = reconciliations.clone();
        async move { reconciliations.run_slot().await }
    });
    let mut most = 0;
    while most < 2 && Instant::now() < waiting_until {
        sleep(Duration::from_millis(20)).await;
        most = most.max(bare.scalar(RECONCILIATION_CONNECTIONS).await);
    }
    sleep(Duration::from_millis(200)).await;
    most = most.max(bare.scalar(RECONCILIATION_CONNECTIONS).await);
    locker.close().await.unwrap();
    let mut runs = Vec::new();
    for reader in readers {
        let (status, body) = reader.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
        runs.push(body["runId"].as_i64().unwrap());
    }
    slot.await.unwrap().unwrap();
    runs.dedup();

    assert_eq!(runs.len(), 1);
    assert_eq!(most, 2);
    assert_eq!(
        bare.scalar("SELECT count(*) FROM ledger_reconciliation_run WHERE reason = 'ON_DEMAND'")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_past_its_budget_ends_timed_out_and_keeps_no_transaction_open() {
    let bare = Bare::start().await;
    let reconciliations = bare.instance("late", timing(Duration::from_secs(1)));
    let address = serve(reconciliation_routes(reconciliations.clone())).await;
    let locker = bare.lock_the_ledger().await;
    let started = Instant::now();

    let (status, body) = get(address, "/ledger/reconciliation").await;
    let took = started.elapsed();
    locker.close().await.unwrap();

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], "LEDGER_RECONCILIATION_TIMED_OUT");
    assert!(took < Duration::from_millis(2500), "{took:?}");
    let run_id = bare
        .scalar("SELECT max(run_id) FROM ledger_reconciliation_run")
        .await;
    assert_eq!(
        bare.run(run_id).await,
        ("TIMED_OUT".to_owned(), Some("INCOMPLETE".to_owned()))
    );
    assert_eq!(bare.scalar(OPEN_RECONCILIATION_TRANSACTIONS).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_instance_that_dies_after_its_claim_leaves_a_run_the_sweep_abandons() {
    let bare = Bare::start().await;
    let failpoints = Arc::new(FailPointRegistry::default());
    fail_parallel::cfg(failpoints.clone(), RECONCILE_AFTER_CLAIM, "panic").unwrap();
    let dying = bare.instance_measured(
        "dying",
        timing(Duration::from_secs(5)),
        &Metrics::default(),
        failpoints,
    );

    let died = tokio::spawn(async move { dying.run_slot().await }).await;
    let running = bare
        .scalar("SELECT count(*) FROM ledger_reconciliation_run WHERE outcome = 'RUNNING'")
        .await;
    let run_id = bare.run_of("dying").await;
    bare.overdue(run_id).await;
    let ran = bare
        .instance("survivor", timing(Duration::from_secs(5)))
        .run_slot()
        .await
        .unwrap();

    assert!(died.unwrap_err().is_panic());
    assert_eq!(running, 1);
    assert_eq!(ran, None);
    assert_eq!(
        bare.run(run_id).await,
        ("ABANDONED".to_owned(), Some("INCOMPLETE".to_owned()))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_instance_that_dies_after_its_read_keeps_no_result_and_the_sweep_abandons_its_run() {
    let bare = Bare::start().await;
    let failpoints = Arc::new(FailPointRegistry::default());
    fail_parallel::cfg(failpoints.clone(), RECONCILE_AFTER_READ, "panic").unwrap();
    let dying = bare.instance_measured(
        "dying",
        timing(Duration::from_secs(5)),
        &Metrics::default(),
        failpoints,
    );

    let died = tokio::spawn(async move { dying.run_slot().await }).await;
    let run_id = bare.run_of("dying").await;
    bare.overdue(run_id).await;
    bare.instance("survivor", timing(Duration::from_secs(5)))
        .run_slot()
        .await
        .unwrap();

    assert!(died.unwrap_err().is_panic());
    assert_eq!(
        bare.run(run_id).await,
        ("ABANDONED".to_owned(), Some("INCOMPLETE".to_owned()))
    );
    assert_eq!(
        bare.scalar("SELECT count(*) FROM ledger_reconciliation_total")
            .await,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_that_comes_after_its_run_was_abandoned_is_not_kept() {
    let bare = Bare::start().await;
    let late = bare.instance("late", timing(Duration::from_secs(5)));
    let claim = late
        .store()
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    let read = late.store().read(&claim).await.unwrap();

    bare.overdue(claim.run_id).await;
    let swept = late
        .store()
        .sweep(Duration::from_millis(200))
        .await
        .unwrap();
    let ended = late.store().finish(&claim, &read).await.unwrap();

    assert_eq!(swept, 1);
    assert_eq!(ended, Ended::Fenced);
    assert_eq!(
        bare.run(claim.run_id).await,
        ("ABANDONED".to_owned(), Some("INCOMPLETE".to_owned()))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_that_comes_after_its_deadline_is_kept_as_timed_out() {
    let bare = Bare::start().await;
    let late = bare.instance("late", timing(Duration::from_secs(5)));
    let claim = late
        .store()
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    let read = late.store().read(&claim).await.unwrap();

    bare.overdue(claim.run_id).await;
    let ended = late.store().finish(&claim, &read).await.unwrap();

    assert_eq!(
        ended,
        Ended::Kept(RunOutcome::TimedOut, ControlResult::Incomplete)
    );
    assert_eq!(
        bare.run(claim.run_id).await,
        ("TIMED_OUT".to_owned(), Some("INCOMPLETE".to_owned()))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_whose_keeping_runs_past_the_deadline_is_not_kept() {
    let service = Money::start().await;
    service
        .applied("/money/increase", &new_request_id(), "7", 1000)
        .await;
    let late = money_service::reconciliations(
        &service.database,
        &service.settings,
        &Metrics::default(),
        "late",
        2,
        timing(Duration::from_secs(5)),
    );
    let claim = late.store().start(Duration::from_secs(5)).await.unwrap();
    let read = late.store().read(&claim).await.unwrap();
    service
        .execute(&format!(
            "UPDATE ledger_reconciliation_run SET deadline_at = clock_timestamp() + interval '400 milliseconds' \
             WHERE run_id = {}",
            claim.run_id
        ))
        .await;
    let mut locker = PgConnection::connect(&service.postgres.owner_url)
        .await
        .unwrap();
    sqlx::raw_sql("BEGIN; LOCK TABLE ledger_reconciliation_total IN ACCESS EXCLUSIVE MODE")
        .execute(&mut locker)
        .await
        .unwrap();

    let released = tokio::spawn(async move {
        sleep(Duration::from_millis(700)).await;
        locker.close().await.unwrap();
    });

    let ended = late.store().finish(&claim, &read).await.unwrap();
    released.await.unwrap();

    assert!(
        matches!(
            ended,
            Ended::Kept(RunOutcome::TimedOut, ControlResult::Incomplete) | Ended::Fenced
        ),
        "{ended:?}"
    );
    let kept: (String, String, i64) = sqlx::query_as(
        "SELECT outcome, result, (SELECT count(*) FROM ledger_reconciliation_total WHERE run_id = $1) \
         FROM ledger_reconciliation_run WHERE run_id = $1",
    )
    .bind(claim.run_id)
    .fetch_one(service.database.pool())
    .await
    .unwrap();
    assert!(
        ["TIMED_OUT", "ABANDONED"].contains(&kept.0.as_str()),
        "{kept:?}"
    );
    assert_eq!((kept.1.as_str(), kept.2), ("INCOMPLETE", 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_whose_commit_comes_past_the_deadline_leaves_no_dead_connection_in_the_pool() {
    let bare = Bare::start().await;
    let failpoints = Arc::new(FailPointRegistry::default());
    fail_parallel::cfg(failpoints.clone(), RECONCILE_BEFORE_COMMIT, "sleep(600)").unwrap();
    let late = bare.instance_measured(
        "late",
        timing(Duration::from_secs(5)),
        &Metrics::default(),
        failpoints,
    );
    let claim = late.store().start(Duration::from_secs(5)).await.unwrap();
    let read = late.store().read(&claim).await.unwrap();
    sqlx::query(
        "UPDATE ledger_reconciliation_run SET deadline_at = clock_timestamp() + interval '300 milliseconds' \
         WHERE run_id = $1",
    )
    .bind(claim.run_id)
    .execute(bare.postgres.owner().await.pool())
    .await
    .unwrap();

    let ended = late.store().finish(&claim, &read).await.unwrap();

    assert!(
        matches!(
            ended,
            Ended::Kept(RunOutcome::TimedOut, ControlResult::Incomplete) | Ended::Fenced
        ),
        "{ended:?}"
    );
    sleep(Duration::from_millis(200)).await;
    let pool = bare.database.pool().clone();
    let mut asked = tokio::task::JoinSet::new();
    for _ in 0..pool.options().get_max_connections() {
        let pool = pool.clone();
        asked.spawn(async move {
            sqlx::query_scalar::<_, i32>("SELECT 1 FROM pg_sleep(0.05)")
                .fetch_one(&pool)
                .await
        });
    }
    let answered = asked.join_all().await;
    assert!(answered.iter().all(Result::is_ok), "{answered:?}");
    for _ in 0..3 {
        late.store().start(Duration::from_secs(5)).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gauges_follow_the_newest_snapshot_and_not_the_newest_run() {
    let bare = Bare::start().await;
    sqlx::raw_sql(
        "INSERT INTO ledger_reconciliation_run \
         (reason, algorithm_version, instance, outcome, result, started_at, deadline_at, read_at, snapshot_xmin, \
          ended_at, entries_counted, lines_counted, wallet_balances, bank_claims) \
         VALUES ('ON_DEMAND', 1, 'newer', 'COMPLETED', 'PASS', now() - interval '20 seconds', \
                 now() - interval '12 seconds', now() - interval '19 seconds', 1, now() - interval '18 seconds', 0, 0, 0, 0); \
         INSERT INTO ledger_reconciliation_run \
         (reason, algorithm_version, instance, outcome, result, started_at, deadline_at, read_at, snapshot_xmin, \
          ended_at, entries_counted, lines_counted, wallet_balances, bank_claims) \
         VALUES ('ON_DEMAND', 1, 'older', 'COMPLETED', 'PASS', now() - interval '60 seconds', \
                 now() - interval '2 seconds', now() - interval '59 seconds', 1, now() - interval '3 seconds', 0, 0, 0, 0)",
    )
    .execute(bare.postgres.owner().await.pool())
    .await
    .unwrap();
    let newer_ended: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM ended_at)::float8 FROM ledger_reconciliation_run WHERE instance = 'newer'",
    )
    .fetch_one(bare.database.pool())
    .await
    .unwrap();
    let metrics = Metrics::default();
    let counting = bare.instance_measured(
        "counting",
        timing(Duration::from_secs(5)),
        &metrics,
        Arc::default(),
    );

    counting.recount().await.unwrap();
    let text = metrics.encode();

    let reconciled = value(&text, "jaypay_ledger_reconciled_timestamp_seconds").unwrap();
    assert!(
        (reconciled - newer_ended).abs() < 1.0,
        "{reconciled} {newer_ended}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_failed_cannot_be_kept_as_passed() {
    let bare = Bare::start().await;

    let refused = sqlx::query(
        "INSERT INTO ledger_reconciliation_run \
         (reason, algorithm_version, instance, outcome, result, started_at, deadline_at, ended_at, failure) \
         VALUES ('ON_DEMAND', 1, 'any', 'FAILED', 'PASS', now(), now() + interval '1 second', now(), 'broken')",
    )
    .execute(bare.postgres.owner().await.pool())
    .await
    .unwrap_err();

    assert_eq!(
        refused
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("23514")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn slots_no_instance_claimed_are_counted_as_missed() {
    let bare = Bare::start().await;
    bare.away_from_the_end_of_a_minute().await;
    sqlx::query(
        "INSERT INTO ledger_reconciliation_run \
         (reason, slot, algorithm_version, instance, outcome, result, started_at, deadline_at, ended_at, failure) \
         VALUES ('SCHEDULED', date_bin('1 minute', now() - interval '5 minutes', timestamptz 'epoch'), 1, 'gone', \
                 'FAILED', 'INCOMPLETE', now() - interval '5 minutes', now() - interval '4 minutes', \
                 now() - interval '4 minutes', 'broken')",
    )
    .execute(bare.postgres.owner().await.pool())
    .await
    .unwrap();
    let metrics = Metrics::default();
    let counting = bare.instance_measured(
        "counting",
        ReconciliationTiming {
            every: Duration::from_secs(60),
            ..timing(Duration::from_secs(5))
        },
        &metrics,
        Arc::default(),
    );

    counting.recount().await.unwrap();

    assert_eq!(
        value(
            &metrics.encode(),
            "jaypay_ledger_reconciliation_slots_missed"
        ),
        Some(4.0)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn slots_of_half_an_hour_are_missed_over_six_hours_and_from_the_first_whole_one() {
    let half_hour = ReconciliationTiming {
        every: Duration::from_secs(1800),
        ..timing(Duration::from_secs(5))
    };
    for (first_slot, claimed_since, missed) in [
        ("7 hours", "{}", 12.0),
        ("7 hours", "{1 hour,30 minutes}", 10.0),
        ("2 hours", "{}", 3.0),
        ("119 minutes", "{90 minutes,1 hour,30 minutes}", 0.0),
        ("119 minutes", "{90 minutes,30 minutes}", 1.0),
        ("1 minute", "{}", 0.0),
    ] {
        let bare = Bare::start().await;
        bare.away_from_the_end_of_a_minute().await;
        sqlx::query(
            "INSERT INTO ledger_reconciliation_run \
             (reason, slot, algorithm_version, instance, outcome, result, started_at, deadline_at, ended_at, failure) \
             SELECT 'SCHEDULED', slot, 1, 'gone', 'FAILED', 'INCOMPLETE', slot, slot + interval '1 minute', slot, 'broken' \
             FROM (SELECT date_bin('30 minutes', now(), timestamptz 'epoch') - before AS slot \
                   FROM unnest($1::text::interval || $2::text::interval[]) AS before) slots",
        )
        .bind(first_slot)
        .bind(claimed_since)
        .execute(bare.postgres.owner().await.pool())
        .await
        .unwrap();
        let metrics = Metrics::default();
        let counting = bare.instance_measured("counting", half_hour, &metrics, Arc::default());

        counting.recount().await.unwrap();

        assert_eq!(
            value(
                &metrics.encode(),
                "jaypay_ledger_reconciliation_slots_missed"
            ),
            Some(missed),
            "{first_slot} {claimed_since}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_instance_that_runs_nothing_serves_the_gauges_of_the_latest_run_another_kept() {
    let service = Money::start().await;
    service
        .applied("/money/increase", &new_request_id(), "7", 1000)
        .await;
    service
        .execute("UPDATE wallet SET balance = balance + 500 WHERE membership_id = 7")
        .await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline
        && sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM ledger_reconciliation_run WHERE result = 'MISMATCH'",
        )
        .fetch_one(service.database.pool())
        .await
        .unwrap()
            == 0
    {
        sleep(Duration::from_millis(100)).await;
    }
    let metrics = Metrics::default();
    let idle = Arc::new(money_service::reconciliations(
        &service.database,
        &service.settings,
        &metrics,
        "idle",
        2,
        timing(Duration::from_secs(5)),
    ));

    idle.recount().await.unwrap();
    let text = metrics.encode();

    assert_eq!(
        value(&text, "jaypay_ledger_difference"),
        Some(-500.0),
        "{text}"
    );
    assert_eq!(value(&text, "jaypay_ledger_mismatched_wallets"), Some(1.0));
    assert!(value(&text, "jaypay_ledger_reconciled_timestamp_seconds").is_some());
    assert!(
        text.contains(
            "jaypay_ledger_reconciliation_last_success_timestamp_seconds{reason=\"SCHEDULED\"}"
        ),
        "{text}"
    );
    assert!(
        !text.contains("jaypay_ledger_reconciliation_runs_total{"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_that_cannot_lock_the_ledger_answers_an_error_and_keeps_its_run_incomplete() {
    let service = Money::start().await;
    let mut locker = PgConnection::connect(&service.postgres.owner_url)
        .await
        .unwrap();
    sqlx::raw_sql("BEGIN; LOCK TABLE ledger_line IN ACCESS EXCLUSIVE MODE")
        .execute(&mut locker)
        .await
        .unwrap();

    let (status, body) = service.get("/ledger/reconciliation?freshness=strict").await;
    locker.close().await.unwrap();

    assert!(!status.is_success(), "{status} {body}");
    let kept: Vec<(String, String)> = sqlx::query_as(
        "SELECT outcome, result FROM ledger_reconciliation_run WHERE reason = 'ON_DEMAND'",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap();
    assert_eq!(kept.len(), 1);
    assert_ne!(kept[0].0, "COMPLETED");
    assert_eq!(kept[0].1, "INCOMPLETE");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_runs_are_listed_and_shown_with_their_findings() {
    let service = Money::start().await;
    service
        .applied("/money/increase", &new_request_id(), "7", 1000)
        .await;
    service
        .execute("UPDATE wallet SET balance = balance + 500 WHERE membership_id = 7")
        .await;

    let (status, read) = service.get("/ledger/reconciliation?freshness=strict").await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["result"], "MISMATCH");
    assert_eq!(read["difference"], -500);
    let run_id = read["runId"].as_i64().unwrap();
    let (status, shown) = service
        .get(&format!("/ledger/reconciliation/runs/{run_id}"))
        .await;
    let (listed_status, listed) = service.get("/ledger/reconciliation/runs?size=1").await;
    let (missing, refused) = service.get("/ledger/reconciliation/runs/0").await;

    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["reason"], "ON_DEMAND");
    assert_eq!(shown["outcome"], "COMPLETED");
    assert_eq!(shown["result"], "MISMATCH");
    assert_eq!(shown["readAt"], read["readAt"]);
    let findings = shown["findings"].as_array().unwrap();
    let wallets = findings
        .iter()
        .find(|finding| finding["invariant"] == "WALLET_DIFFERS")
        .unwrap();
    assert_eq!(wallets["gating"], true);
    assert_eq!(wallets["counted"], 1);
    assert_eq!(wallets["sample"], serde_json::json!(["7"]));
    let difference = findings
        .iter()
        .find(|finding| finding["invariant"] == "DIFFERENCE_NOT_ZERO")
        .unwrap();
    assert_eq!(difference["amount"], -500);
    assert_eq!(listed_status, StatusCode::OK, "{listed}");
    assert_eq!(listed["runs"].as_array().unwrap().len(), 1);
    assert!(listed["nextBefore"].is_i64(), "{listed}");
    assert_eq!(missing, StatusCode::NOT_FOUND);
    assert_eq!(refused["error"], "RECONCILIATION_RUN_NOT_FOUND");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_strict_read_never_gets_a_snapshot_taken_before_it_was_asked_for() {
    let bare = Bare::start().await;
    let reconciliations = bare.instance("strict", timing(Duration::from_secs(5)));
    let locker = bare.lock_the_ledger().await;
    let read = |freshness| {
        let reconciliations = reconciliations.clone();
        tokio::spawn(async move { reconciliations.read_now(freshness, soon()).await })
    };

    let first = read(Freshness::Shared);
    bare.a_read_waits_on_the_ledger().await;
    let sharing = read(Freshness::Shared);
    sqlx::query(
        "INSERT INTO account_balance (account_type, account_owner, currency, booked) \
         VALUES ('MERCHANT_PAYABLES', '9', 'KRW', 300)",
    )
    .execute(bare.postgres.owner().await.pool())
    .await
    .unwrap();
    let strict = read(Freshness::Strict);
    sleep(Duration::from_millis(200)).await;
    locker.close().await.unwrap();
    let first = first.await.unwrap().unwrap();
    let sharing = sharing.await.unwrap().unwrap();
    let strict = strict.await.unwrap().unwrap();

    assert_eq!(sharing.run_id, first.run_id);
    assert_eq!(first.scoped.scope, RunScope::Clean);
    assert_ne!(strict.run_id, first.run_id);
    assert_eq!(strict.freshness, Freshness::Strict);
    assert_eq!(sharing.freshness, Freshness::Shared);
    assert_eq!(strict.scoped.scope, RunScope::MerchantOnly);
    assert_eq!(strict.scoped.merchants_differing(), vec![9]);
    assert_eq!(bare.runs_asked().await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_asked_for_one_after_another_start_at_least_the_spacing_apart() {
    let bare = Bare::start().await;
    let reconciliations = bare.instance("spaced", spaced(Duration::from_secs(1), 64));

    let asked = Instant::now();
    let first = reconciliations
        .read_now(Freshness::Strict, soon())
        .await
        .unwrap();
    let between = asked.elapsed();
    let second = reconciliations
        .read_now(Freshness::Strict, soon())
        .await
        .unwrap();

    assert_ne!(second.run_id, first.run_id);
    assert!(between < Duration::from_secs(1), "{between:?}");
    assert!(
        asked.elapsed() >= Duration::from_secs(1),
        "{:?}",
        asked.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_caller_past_the_limit_is_told_to_come_back_and_the_others_are_served() {
    let bare = Bare::start().await;
    let reconciliations = bare.instance("crowded", spaced(Duration::ZERO, 64));
    let locker = bare.lock_the_ledger().await;
    let readers: Vec<_> = (0..64)
        .map(|_| {
            let reconciliations = reconciliations.clone();
            tokio::spawn(async move { reconciliations.read_now(Freshness::Shared, soon()).await })
        })
        .collect();
    bare.a_read_waits_on_the_ledger().await;
    sleep(Duration::from_millis(300)).await;

    let shared = reconciliations.read_now(Freshness::Shared, soon()).await;
    let strict = reconciliations.read_now(Freshness::Strict, soon()).await;
    locker.close().await.unwrap();
    let mut runs = Vec::new();
    for reader in readers {
        runs.push(reader.await.unwrap().unwrap().run_id);
    }
    runs.dedup();

    assert_eq!(
        shared.unwrap_err(),
        ReadRefused::Overloaded(Duration::from_secs(1))
    );
    assert!(
        matches!(strict, Err(ReadRefused::Overloaded(_))),
        "{strict:?}"
    );
    assert_eq!(runs.len(), 1);
    assert_eq!(bare.runs_asked().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn callers_that_are_not_a_service_leave_the_other_places_to_the_services() {
    let bare = Bare::start().await;
    let reconciliations = bare.instance("staffed", spaced(Duration::ZERO, 64));
    let locker = bare.lock_the_ledger().await;
    let staff = |reconciliations: Arc<Reconciliations>| async move {
        reconciliations
            .read(Asked {
                freshness: Freshness::Shared,
                deadline: soon(),
                pace: Pace::AtOnce,
                caller: Caller::NotAService,
            })
            .await
    };
    let readers: Vec<_> = (0..ASKED_AT_ONCE.callers_not_a_service)
        .map(|_| tokio::spawn(staff(reconciliations.clone())))
        .collect();
    bare.a_read_waits_on_the_ledger().await;
    sleep(Duration::from_millis(300)).await;

    let one_more_of_the_staff = staff(reconciliations.clone()).await;
    let service = {
        let reconciliations = reconciliations.clone();
        tokio::spawn(async move { reconciliations.read_now(Freshness::Shared, soon()).await })
    };
    sleep(Duration::from_millis(200)).await;
    locker.close().await.unwrap();

    assert!(
        matches!(one_more_of_the_staff, Err(ReadRefused::Overloaded(_))),
        "{one_more_of_the_staff:?}"
    );
    assert!(service.await.unwrap().is_ok());
    for reader in readers {
        assert!(reader.await.unwrap().is_ok());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_strict_read_that_cannot_start_before_its_deadline_is_refused_at_once() {
    let bare = Bare::start().await;
    let reconciliations = bare.instance("hurried", spaced(Duration::from_secs(5), 64));
    reconciliations
        .read_now(Freshness::Strict, soon())
        .await
        .unwrap();
    let asked = Instant::now();

    let refused = reconciliations
        .read_now(Freshness::Strict, asked + Duration::from_secs(6))
        .await;

    assert!(asked.elapsed() < Duration::from_millis(500));
    let Err(ReadRefused::Overloaded(retry_after)) = refused else {
        panic!("{refused:?}");
    };
    assert!(
        (Duration::from_secs(4)..=Duration::from_secs(5)).contains(&retry_after),
        "{retry_after:?}"
    );
    assert_eq!(bare.runs_asked().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_strict_read_whose_read_cannot_start_in_time_is_answered_busy_and_not_timed_out() {
    let bare = Bare::start().await;
    let reconciliations = bare.instance("behind", timing(Duration::from_secs(5)));
    let locker = bare.lock_the_ledger().await;
    let running = {
        let reconciliations = reconciliations.clone();
        tokio::spawn(async move { reconciliations.read_now(Freshness::Shared, soon()).await })
    };
    bare.a_read_waits_on_the_ledger().await;

    let refused = reconciliations
        .read_now(
            Freshness::Strict,
            Instant::now() + Duration::from_millis(5200),
        )
        .await;
    locker.close().await.unwrap();
    let _ = running.await;

    assert!(
        matches!(refused, Err(ReadRefused::Overloaded(_))),
        "{refused:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_cannot_wait_for_the_running_read_to_end_is_refused_at_once_instead_of_sharing_it()
 {
    let bare = Bare::start().await;
    let reconciliations = bare.instance("sharing", timing(Duration::from_secs(5)));
    let locker = bare.lock_the_ledger().await;
    let running = {
        let reconciliations = reconciliations.clone();
        tokio::spawn(async move { reconciliations.read_now(Freshness::Shared, soon()).await })
    };
    bare.a_read_waits_on_the_ledger().await;

    let asked = Instant::now();
    let refused = reconciliations
        .read_now(Freshness::Shared, asked + Duration::from_secs(3))
        .await;
    let took = asked.elapsed();
    locker.close().await.unwrap();

    assert!(
        matches!(refused, Err(ReadRefused::Overloaded(_))),
        "{refused:?}"
    );
    assert!(took < Duration::from_secs(1), "{took:?}");
    assert!(running.await.unwrap().is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_asked_as_before_starts_the_spaced_read_waiting_for_its_turn_at_once() {
    let bare = Bare::start().await;
    let reconciliations = bare.instance(
        "hurried",
        ReconciliationTiming {
            asked: AskedReads {
                spacing: Duration::from_secs(10),
                shared_for: Duration::ZERO,
                ..ASKED_AT_ONCE
            },
            ..timing(Duration::from_secs(5))
        },
    );
    reconciliations
        .read_now(Freshness::Strict, soon())
        .await
        .unwrap();
    let waiting = {
        let reconciliations = reconciliations.clone();
        tokio::spawn(async move { reconciliations.read_now(Freshness::Strict, soon()).await })
    };
    sleep(Duration::from_millis(200)).await;

    let asked = Instant::now();
    let as_before = reconciliations
        .read(Asked {
            freshness: Freshness::Shared,
            deadline: soon(),
            pace: Pace::AtOnce,
            caller: Caller::NotAService,
        })
        .await;
    let took = asked.elapsed();

    assert!(as_before.is_ok(), "{as_before:?}");
    assert!(took < Duration::from_secs(3), "{took:?}");
    assert!(waiting.await.unwrap().is_ok());
    assert_eq!(bare.runs_asked().await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_strict_read_asked_while_a_read_runs_waits_for_it_and_is_served_when_its_deadline_allows()
{
    let bare = Bare::start().await;
    let reconciliations = bare.instance("after", timing(Duration::from_secs(5)));
    let locker = bare.lock_the_ledger().await;
    let running = {
        let reconciliations = reconciliations.clone();
        tokio::spawn(async move { reconciliations.read_now(Freshness::Shared, soon()).await })
    };
    bare.a_read_waits_on_the_ledger().await;
    let strict = {
        let reconciliations = reconciliations.clone();
        tokio::spawn(async move {
            reconciliations
                .read_now(Freshness::Strict, Instant::now() + Duration::from_secs(9))
                .await
        })
    };
    sleep(Duration::from_millis(200)).await;
    locker.close().await.unwrap();

    let first = running.await.unwrap().unwrap();
    let after = strict.await.unwrap().unwrap();
    assert_ne!(after.run_id, first.run_id);
}

#[tokio::test(flavor = "multi_thread")]
async fn callers_that_leave_end_neither_the_read_of_the_others_nor_start_one_for_nobody() {
    let bare = Bare::start().await;
    let reconciliations = bare.instance("leaving", timing(Duration::from_secs(5)));
    let locker = bare.lock_the_ledger().await;
    let read = |freshness| {
        let reconciliations = reconciliations.clone();
        tokio::spawn(async move { reconciliations.read_now(freshness, soon()).await })
    };

    let staying = read(Freshness::Shared);
    bare.a_read_waits_on_the_ledger().await;
    let leaving = read(Freshness::Shared);
    let queued = read(Freshness::Strict);
    sleep(Duration::from_millis(200)).await;
    leaving.abort();
    queued.abort();
    locker.close().await.unwrap();

    assert!(staying.await.unwrap().is_ok());
    sleep(Duration::from_millis(500)).await;
    assert_eq!(bare.runs_asked().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reconciliation_route_answers_strict_reads_refuses_bad_requests_and_says_when_to_come_back()
 {
    let bare = Bare::start().await;
    let metrics = Metrics::default();
    let reconciliations = bare.instance_measured(
        "routed",
        ReconciliationTiming {
            asked: AskedReads {
                spacing: Duration::from_secs(10),
                shared_for: Duration::ZERO,
                ..ASKED_AT_ONCE
            },
            ..timing(Duration::from_secs(5))
        },
        &metrics,
        Arc::default(),
    );
    let address = serve(reconciliation_routes(reconciliations)).await;
    let client = reqwest::Client::new();
    let ask = |path: &str, deadline: Option<&str>| {
        let mut request = client
            .get(format!("http://{address}{path}"))
            .header("x-jaypay-service", "payment-service");
        if let Some(deadline) = deadline {
            request = request.header("x-jaypay-deadline-ms", deadline);
        }
        request.send()
    };

    let strict = ask("/ledger/reconciliation?freshness=strict", None)
        .await
        .unwrap();
    let strict_status = strict.status();
    let strict: Value = strict.json().await.unwrap();
    let hurried = ask("/ledger/reconciliation?freshness=strict", None)
        .await
        .unwrap();
    let asked_as_before = Instant::now();
    let as_before = ask("/ledger/reconciliation", None).await.unwrap();
    let as_before_took = asked_as_before.elapsed();
    let viewer = client
        .get(format!("http://{address}/ledger/reconciliation"))
        .header("x-jaypay-staff", "kim")
        .send()
        .await
        .unwrap();
    let mut refused = Vec::new();
    for (path, deadline) in [
        ("/ledger/reconciliation?freshness=fresh", None),
        (
            "/ledger/reconciliation?freshness=strict&freshness=strict",
            None,
        ),
        ("/ledger/reconciliation?fresh=strict", None),
        ("/ledger/reconciliation", Some("0")),
        ("/ledger/reconciliation", Some("soon")),
        ("/ledger/reconciliation", Some("-5")),
        ("/ledger/reconciliation", Some("6999")),
    ] {
        let answer = ask(path, deadline).await.unwrap();
        refused.push((
            answer.status(),
            answer.json::<Value>().await.unwrap()["error"].clone(),
        ));
    }

    assert_eq!(strict_status, StatusCode::OK, "{strict}");
    assert_eq!(strict["freshness"], "STRICT");
    assert_eq!(strict["contract"], 2);
    assert_eq!(hurried.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry_after: u64 = hurried.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((9..=10).contains(&retry_after), "{retry_after}");
    assert_eq!(as_before.status(), StatusCode::OK);
    assert_eq!(
        as_before.json::<Value>().await.unwrap()["freshness"],
        "SHARED"
    );
    assert!(
        as_before_took < Duration::from_secs(5),
        "{as_before_took:?}"
    );
    assert_eq!(
        hurried.json::<Value>().await.unwrap()["error"],
        "RECONCILIATION_BUSY"
    );
    assert_eq!(viewer.status(), StatusCode::TOO_MANY_REQUESTS);
    for (status, error) in refused {
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error, "INVALID_RECONCILIATION_REQUEST");
    }
    let text = metrics.encode();
    for (series, count) in [
        (
            r#"jaypay_ledger_reconciliation_asked_total{freshness="STRICT",answer="served"}"#,
            1.0,
        ),
        (
            r#"jaypay_ledger_reconciliation_asked_total{freshness="STRICT",answer="busy"}"#,
            1.0,
        ),
        (
            r#"jaypay_ledger_reconciliation_asked_total{freshness="SHARED",answer="served"}"#,
            1.0,
        ),
        (
            r#"jaypay_ledger_reconciliation_asked_total{freshness="SHARED",answer="busy"}"#,
            1.0,
        ),
    ] {
        assert_eq!(value(&text, series), Some(count), "{text}");
    }
}

const LOPSIDED: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('lopsided', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('lopsided', 'BANK', '', 1, 'KRW')";

impl Bare {
    async fn holding(sql: &'static str) -> Self {
        let bare = Self::start().await;
        sqlx::raw_sql(sql)
            .execute(bare.postgres.owner().await.pool())
            .await
            .unwrap();
        bare
    }

    async fn open_blocks(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT cause FROM payout_block WHERE closed_at IS NULL AND scope = 'GLOBAL' ORDER BY cause",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn block_events(&self) -> Vec<(String, String, i64, i64)> {
        sqlx::query_as(
            "SELECT block.cause, event.kind, event.run_id, event.revision \
             FROM payout_block_event event JOIN payout_block block USING (block_id) ORDER BY event.event_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn revision(&self) -> i64 {
        self.scalar("SELECT revision FROM payout_control").await
    }

    async fn a_gap_left_by_0_23_0(&self, run_id: i64) {
        sqlx::query(A_GAP_OPENED_AS_0_23_0_DID)
            .bind(run_id)
            .execute(self.postgres.owner().await.pool())
            .await
            .unwrap();
    }
}

const A_GAP_OPENED_AS_0_23_0_DID: &str = "\
WITH control AS ( \
  UPDATE payout_control SET revision = revision + 1, changed_at = now() RETURNING incarnation, revision \
), block AS ( \
  INSERT INTO payout_block (scope, cause, opened_incarnation, opened_at, opened_revision, \
    last_observed_incarnation, last_observed_revision) \
  SELECT 'GLOBAL', 'EVIDENCE_GAP', incarnation, clock_timestamp(), revision, incarnation, revision \
  FROM control RETURNING block_id \
) \
INSERT INTO payout_block_event (block_id, kind, incarnation, revision, run_id, occurred_at) \
SELECT block.block_id, 'OPENED', control.incarnation, control.revision, $1, clock_timestamp() \
FROM block, control";

fn unread() -> Unread {
    Unread::Failed("The ledger was not read".to_owned())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mismatch_opens_the_block_of_the_ledger_and_the_next_one_is_an_observation_of_it() {
    let bare = Bare::holding(LOPSIDED).await;
    let instance = bare.instance("finding", timing(Duration::from_secs(5)));
    let store = instance.store();

    let first = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    let read = store.read(&first).await.unwrap();
    let ended = store.finish(&first, &read).await.unwrap();
    let second = store.start(Duration::from_secs(5)).await.unwrap();
    let read = store.read(&second).await.unwrap();
    store.finish(&second, &read).await.unwrap();

    assert_eq!(
        ended,
        Ended::Kept(RunOutcome::Completed, ControlResult::Mismatch)
    );
    assert_eq!(bare.open_blocks().await, ["LEDGER"]);
    assert_eq!(
        bare.block_events().await,
        [
            (
                "LEDGER".to_owned(),
                "OPENED".to_owned(),
                first.run_id,
                AT_ITS_BIRTH + 1
            ),
            (
                "LEDGER".to_owned(),
                "OBSERVED".to_owned(),
                second.run_id,
                AT_ITS_BIRTH + 2
            ),
        ]
    );
    assert_eq!(bare.revision().await, AT_ITS_BIRTH + 2);
    let observed: Vec<Option<i64>> = sqlx::query_scalar(
        "SELECT observed_revision FROM ledger_reconciliation_run ORDER BY run_id",
    )
    .fetch_all(bare.database.pool())
    .await
    .unwrap();
    assert_eq!(observed, [Some(AT_ITS_BIRTH), Some(AT_ITS_BIRTH + 1)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_run_changes_nothing_of_the_control() {
    let bare = Bare::start().await;
    let instance = bare.instance("clean", timing(Duration::from_secs(5)));

    assert_eq!(
        instance.run_slot().await.unwrap(),
        Some(Ended::Kept(
            RunOutcome::Completed,
            ControlResult::NotApplicable
        ))
    );
    assert_eq!(bare.open_blocks().await, [] as [String; 0]);
    assert_eq!(bare.block_events().await, []);
    assert_eq!(bare.revision().await, AT_ITS_BIRTH);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_is_not_read_opens_no_block_whether_it_was_scheduled_or_asked_for() {
    let bare = Bare::start().await;
    let instance = bare.instance("failing", timing(Duration::from_secs(5)));
    let store = instance.store();

    let asked = store.start(Duration::from_secs(5)).await.unwrap();
    store.not_read(&asked, &unread()).await.unwrap();
    assert_eq!(bare.open_blocks().await, [] as [String; 0]);
    assert_eq!(bare.revision().await, AT_ITS_BIRTH);

    let scheduled = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    store.not_read(&scheduled, &unread()).await.unwrap();
    let again = store.not_read(&scheduled, &unread()).await.unwrap();

    assert_eq!(again, Ended::Fenced);
    assert_eq!(bare.run(scheduled.run_id).await.0, "FAILED");
    assert_eq!(bare.open_blocks().await, [] as [String; 0]);
    assert_eq!(bare.block_events().await, []);
    assert_eq!(bare.revision().await, AT_ITS_BIRTH);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_complete_read_taken_after_an_evidence_gap_closes_it_and_one_taken_before_does_not() {
    let bare = Bare::start().await;
    let instance = bare.instance("reading", timing(Duration::from_secs(5)));
    let store = instance.store();
    let before = store.start(Duration::from_secs(5)).await.unwrap();
    let read_before = store.read(&before).await.unwrap();
    let scheduled = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    store.not_read(&scheduled, &unread()).await.unwrap();
    bare.a_gap_left_by_0_23_0(scheduled.run_id).await;

    store.finish(&before, &read_before).await.unwrap();
    assert_eq!(bare.open_blocks().await, ["EVIDENCE_GAP"]);
    assert_eq!(bare.revision().await, AT_ITS_BIRTH + 1);

    let after = store.start(Duration::from_secs(5)).await.unwrap();
    let read_after = store.read(&after).await.unwrap();
    let ended = store.finish(&after, &read_after).await.unwrap();

    assert_eq!(
        ended,
        Ended::Kept(RunOutcome::Completed, ControlResult::NotApplicable)
    );
    assert_eq!(bare.open_blocks().await, [] as [String; 0]);
    assert_eq!(
        bare.block_events().await[1],
        (
            "EVIDENCE_GAP".to_owned(),
            "CLOSED".to_owned(),
            after.run_id,
            AT_ITS_BIRTH + 2
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mismatch_closes_an_evidence_gap_only_together_with_the_block_of_the_ledger() {
    let bare = Bare::holding(LOPSIDED).await;
    let instance = bare.instance("finding", timing(Duration::from_secs(5)));
    let store = instance.store();
    let scheduled = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    store.not_read(&scheduled, &unread()).await.unwrap();
    bare.a_gap_left_by_0_23_0(scheduled.run_id).await;

    let asked = store.start(Duration::from_secs(5)).await.unwrap();
    let read = store.read(&asked).await.unwrap();
    store.finish(&asked, &read).await.unwrap();

    assert_eq!(bare.open_blocks().await, ["LEDGER"]);
    assert_eq!(bare.revision().await, AT_ITS_BIRTH + 2);
    assert_eq!(
        bare.block_events().await[1..],
        [
            (
                "LEDGER".to_owned(),
                "OPENED".to_owned(),
                asked.run_id,
                AT_ITS_BIRTH + 2
            ),
            (
                "EVIDENCE_GAP".to_owned(),
                "CLOSED".to_owned(),
                asked.run_id,
                AT_ITS_BIRTH + 2
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_run_never_closes_the_block_of_the_ledger() {
    let bare = Bare::holding(LOPSIDED).await;
    let instance = bare.instance("finding", timing(Duration::from_secs(5)));
    let store = instance.store();
    let found = store.start(Duration::from_secs(5)).await.unwrap();
    let read = store.read(&found).await.unwrap();
    store.finish(&found, &read).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
         VALUES ('lopsided', 'FEE_REVENUE', '', -1, 'KRW')",
    )
    .execute(bare.postgres.owner().await.pool())
    .await
    .unwrap();

    let clean = store.start(Duration::from_secs(5)).await.unwrap();
    let read = store.read(&clean).await.unwrap();
    let ended = store.finish(&clean, &read).await.unwrap();

    assert_eq!(
        ended,
        Ended::Kept(RunOutcome::Completed, ControlResult::Pass)
    );
    assert_eq!(bare.open_blocks().await, ["LEDGER"]);
    assert_eq!(bare.revision().await, AT_ITS_BIRTH + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_of_another_incarnation_opens_the_block_of_the_ledger_and_closes_no_evidence_gap() {
    let bare = Bare::holding(LOPSIDED).await;
    let instance = bare.instance("restored", timing(Duration::from_secs(5)));
    let store = instance.store();
    let scheduled = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    store.not_read(&scheduled, &unread()).await.unwrap();
    bare.a_gap_left_by_0_23_0(scheduled.run_id).await;
    let asked = store.start(Duration::from_secs(5)).await.unwrap();
    let read = store.read(&asked).await.unwrap();
    sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(bare.postgres.owner().await.pool())
        .await
        .unwrap();

    store.finish(&asked, &read).await.unwrap();

    assert_eq!(bare.open_blocks().await, ["EVIDENCE_GAP", "LEDGER"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_the_sweep_abandons_opens_no_block_and_its_late_mismatch_adds_nothing() {
    let bare = Bare::holding(LOPSIDED).await;
    let instance = bare.instance("late", timing(Duration::from_secs(5)));
    let store = instance.store();
    let claim = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    let read = store.read(&claim).await.unwrap();
    bare.overdue(claim.run_id).await;

    store.sweep(Duration::from_millis(200)).await.unwrap();
    let ended = store.finish(&claim, &read).await.unwrap();
    let swept_again = store.sweep(Duration::from_millis(200)).await.unwrap();

    assert_eq!(ended, Ended::Fenced);
    assert_eq!(swept_again, 0);
    assert_eq!(bare.run(claim.run_id).await.0, "ABANDONED");
    assert_eq!(bare.open_blocks().await, [] as [String; 0]);
    assert_eq!(bare.block_events().await, []);
    assert_eq!(bare.revision().await, AT_ITS_BIRTH);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_that_waits_for_the_control_past_its_deadline_is_not_kept_and_opens_no_block() {
    let bare = Bare::holding(LOPSIDED).await;
    let instance = bare.instance("waiting", timing(Duration::from_secs(1)));
    let store = instance.store();
    let claim = store.start(Duration::from_secs(1)).await.unwrap();
    let read = store.read(&claim).await.unwrap();
    let mut holder = PgConnection::connect(&bare.postgres.owner_url)
        .await
        .unwrap();
    sqlx::raw_sql("BEGIN; SELECT 1 FROM payout_control FOR UPDATE")
        .execute(&mut holder)
        .await
        .unwrap();

    let kept = store.finish(&claim, &read).await;
    holder.close().await.unwrap();

    assert_eq!(
        kept,
        Ok(Ended::Kept(RunOutcome::TimedOut, ControlResult::Incomplete))
    );
    assert_eq!(bare.run(claim.run_id).await.0, "TIMED_OUT");
    assert_eq!(bare.open_blocks().await, [] as [String; 0]);
    assert_eq!(bare.revision().await, AT_ITS_BIRTH);
}

impl Bare {
    async fn enforce(&self, evidence_max_age_seconds: i32) {
        sqlx::query(
            "UPDATE payout_control SET enforced_since = clock_timestamp(), evidence_max_age_seconds = $1",
        )
        .bind(evidence_max_age_seconds)
        .execute(self.database.pool())
        .await
        .unwrap();
    }

    async fn gate(&self) -> PayoutGate {
        let mut transaction = self.database.pool().begin().await.unwrap();
        gate_until_the_commit(&mut transaction, "1").await.unwrap()
    }

    async fn completed(&self) {
        let instance = self.instance("evidence", timing(Duration::from_secs(5)));
        let claim = instance
            .store()
            .start(Duration::from_secs(5))
            .await
            .unwrap();
        let read = instance.store().read(&claim).await.unwrap();
        instance.store().finish(&claim, &read).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gate_of_a_payout_is_closed_until_the_control_says_since_when() {
    let bare = Bare::used_before_the_handover().await;

    assert_eq!(
        bare.gate().await,
        PayoutGate::Blocked(PayoutBlockedBy::NotEnforced)
    );
    bare.enforce(60).await;
    assert_eq!(
        bare.gate().await,
        PayoutGate::Blocked(PayoutBlockedBy::EvidenceTooOld)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gate_of_a_payout_is_open_only_while_a_complete_read_of_this_incarnation_is_young_enough()
 {
    let bare = Bare::start().await;
    bare.enforce(60).await;
    bare.completed().await;
    assert_eq!(bare.gate().await, PayoutGate::Open);

    sqlx::query("UPDATE ledger_reconciliation_run SET read_at = read_at - interval '61 seconds'")
        .execute(bare.postgres.owner().await.pool())
        .await
        .unwrap();
    assert_eq!(
        bare.gate().await,
        PayoutGate::Blocked(PayoutBlockedBy::EvidenceTooOld)
    );

    bare.completed().await;
    assert_eq!(bare.gate().await, PayoutGate::Open);
    sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(bare.postgres.owner().await.pool())
        .await
        .unwrap();
    assert_eq!(
        bare.gate().await,
        PayoutGate::Blocked(PayoutBlockedBy::EvidenceTooOld)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gate_of_a_payout_stays_open_beside_a_scheduled_run_past_its_deadline_that_nobody_ended()
 {
    let bare = Bare::start().await;
    bare.enforce(60).await;
    bare.completed().await;
    let instance = bare.instance("stopped", timing(Duration::from_secs(5)));
    let asked = instance
        .store()
        .start(Duration::from_secs(5))
        .await
        .unwrap();
    bare.overdue(asked.run_id).await;
    assert_eq!(bare.gate().await, PayoutGate::Open);

    let scheduled = instance
        .store()
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bare.gate().await, PayoutGate::Open);
    bare.overdue(scheduled.run_id).await;

    assert_eq!(bare.run(scheduled.run_id).await.0, "RUNNING");
    assert_eq!(bare.gate().await, PayoutGate::Open);
    assert_eq!(bare.open_blocks().await, [] as [String; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gate_of_a_payout_is_closed_by_an_open_block_of_a_run_and_opens_when_the_gap_is_closed()
{
    let bare = Bare::start().await;
    bare.enforce(60).await;
    bare.completed().await;
    let instance = bare.instance("failing", timing(Duration::from_secs(5)));
    let scheduled = instance
        .store()
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    instance
        .store()
        .not_read(&scheduled, &unread())
        .await
        .unwrap();
    bare.a_gap_left_by_0_23_0(scheduled.run_id).await;
    assert_eq!(
        bare.gate().await,
        PayoutGate::Blocked(PayoutBlockedBy::Block)
    );

    bare.completed().await;

    assert_eq!(bare.gate().await, PayoutGate::Open);
}

const BALANCED_AGAIN: &str = "\
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
VALUES ('lopsided', 'FEE_REVENUE', '', -1, 'KRW')";

struct Lifting {
    bare: Bare,
    instance: Arc<Reconciliations>,
    address: std::net::SocketAddr,
    client: reqwest::Client,
}

impl Lifting {
    async fn of(bare: Bare) -> Self {
        let instance = bare.instance("lifting", timing(Duration::from_secs(5)));
        let address = serve(payout_ledger_lift_routes(instance.clone())).await;
        Self {
            bare,
            instance,
            address,
            client: reqwest::Client::new(),
        }
    }

    async fn with_a_mismatch_found() -> (Self, i64) {
        let lifting = Self::of(Bare::holding(LOPSIDED).await).await;
        lifting.reconciled().await;
        let block = lifting.block_of("LEDGER").await;
        (lifting, block)
    }

    async fn reconciled(&self) -> Ended {
        let store = self.instance.store();
        let claim = store.start(Duration::from_secs(5)).await.unwrap();
        let read = store.read(&claim).await.unwrap();
        store.finish(&claim, &read).await.unwrap()
    }

    async fn block_of(&self, cause: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT block_id FROM payout_block WHERE closed_at IS NULL AND cause = $1",
        )
        .bind(cause)
        .fetch_one(self.bare.database.pool())
        .await
        .unwrap()
    }

    async fn sql(&self, sql: &'static str) {
        sqlx::raw_sql(sql)
            .execute(self.bare.postgres.owner().await.pool())
            .await
            .unwrap();
    }

    fn lift_asked_of(
        &self,
        address: &str,
        block: i64,
        key: &str,
        staff: &str,
    ) -> reqwest::RequestBuilder {
        self.client
            .post(format!(
                "http://{address}/ledger/payout-blocks/{block}/lift-by-reconciliation"
            ))
            .header("content-type", "application/json")
            .header("x-jaypay-service", "payment-service")
            .body(
                serde_json::json!({
                    "commandKey": key,
                    "staff": staff,
                    "reasonCode": "OTHER",
                    "reason": "The ledger was corrected.",
                    "reference": "CASE-7",
                })
                .to_string(),
            )
    }

    async fn lift_as(&self, block: i64, key: &str, staff: &str) -> (StatusCode, Value) {
        let answer = self
            .lift_asked_of(&self.address.to_string(), block, key, staff)
            .send()
            .await
            .unwrap();
        (answer.status(), answer.json().await.unwrap())
    }

    async fn lift(&self, block: i64, key: &str) -> (StatusCode, Value) {
        self.lift_as(block, key, "lee").await
    }

    async fn asked(&self, block: i64, key: &str) -> LiftAsked {
        let by = StaffReason {
            code: "OTHER",
            note: "The ledger was corrected.".to_owned(),
            reference: Some("CASE-7".to_owned()),
            staff: "lee".to_owned(),
        };
        let mut transaction = self.bare.database.pool().begin().await.unwrap();
        let asked = ledger_lift_asked(
            &mut transaction,
            &LedgerLift {
                key,
                block_id: block,
                by: &by,
            },
        )
        .await
        .unwrap();
        transaction.commit().await.unwrap();
        asked
    }

    async fn read_for(&self, block: i64, key: &str) -> (Claim, Read) {
        let store = self.instance.store();
        let claim = Claim {
            lift: Some(LiftOf {
                key: key.to_owned(),
                block_id: block,
            }),
            ..store.start(Duration::from_secs(5)).await.unwrap()
        };
        let read = store.read(&claim).await.unwrap();
        (claim, read)
    }

    async fn receipt(&self, key: &str) -> (String, Option<i64>) {
        sqlx::query_as("SELECT outcome, run_id FROM payout_control_command WHERE command_key = $1")
            .bind(key)
            .fetch_one(self.bare.database.pool())
            .await
            .unwrap()
    }

    async fn runs(&self) -> i64 {
        self.bare
            .scalar("SELECT count(*) FROM ledger_reconciliation_run")
            .await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_by_reconciliation_closes_the_named_block_once_the_ledger_passes_and_a_repeat_reads_nothing_again()
 {
    let (lifting, block) = Lifting::with_a_mismatch_found().await;
    lifting.sql(BALANCED_AGAIN).await;

    let (status, lifted) = lifting.lift(block, "lift-1").await;

    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["outcome"], "LIFTED");
    assert_eq!(lifted["cause"], "LEDGER");
    assert_eq!(lifted["revision"], AT_ITS_BIRTH + 2);
    assert_eq!(lifted["runId"], 2);
    assert_eq!(lifting.bare.open_blocks().await, [] as [String; 0]);
    let runs = lifting.runs().await;
    let (status, again) = lifting.lift(block, "lift-1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(again, lifted);
    assert_eq!(lifting.runs().await, runs);
    assert_eq!(lifting.bare.revision().await, AT_ITS_BIRTH + 2);
    let (status, other) = lifting.lift_as(block, "lift-1", "park").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(other["error"], "COMMAND_KEY_REUSED");
    let lifts: i64 = lifting
        .bare
        .scalar("SELECT count(*) FROM payout_block_event WHERE kind = 'LIFTED' AND command_key = 'lift-1'")
        .await;
    assert_eq!(lifts, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_by_reconciliation_that_finds_the_mismatch_again_keeps_the_block_and_its_answer() {
    let (lifting, block) = Lifting::with_a_mismatch_found().await;

    let (status, refused) = lifting.lift(block, "lift-1").await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "LEDGER_MISMATCH_FOUND");
    assert_eq!(lifting.bare.open_blocks().await, ["LEDGER"]);
    assert_eq!(
        lifting.receipt("lift-1").await,
        ("MISMATCH_FOUND".to_owned(), Some(2))
    );
    lifting.sql(BALANCED_AGAIN).await;
    let (status, again) = lifting.lift(block, "lift-1").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(again["error"], "LEDGER_MISMATCH_FOUND");
    assert_eq!(lifting.bare.open_blocks().await, ["LEDGER"]);
    let (status, lifted) = lifting.lift(block, "lift-2").await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_by_reconciliation_closes_only_the_block_it_names_and_leaves_an_evidence_gap_open() {
    let (lifting, block) = Lifting::with_a_mismatch_found().await;
    let store = lifting.instance.store();
    let scheduled = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    store.not_read(&scheduled, &unread()).await.unwrap();
    lifting.bare.a_gap_left_by_0_23_0(scheduled.run_id).await;
    lifting.sql(BALANCED_AGAIN).await;

    let (status, lifted) = lifting.lift(block, "lift-1").await;

    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifting.bare.open_blocks().await, ["EVIDENCE_GAP"]);
    assert_eq!(
        lifting.reconciled().await,
        Ended::Kept(RunOutcome::Completed, ControlResult::Pass)
    );
    assert_eq!(lifting.bare.open_blocks().await, [] as [String; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_read_for_a_lift_lifts_nothing_once_a_correction_of_the_ledger_raised_the_revision()
{
    let (lifting, block) = Lifting::with_a_mismatch_found().await;
    lifting.sql(BALANCED_AGAIN).await;
    assert_eq!(lifting.asked(block, "lift-1").await, LiftAsked::ToRead);
    let (claim, read) = lifting.read_for(block, "lift-1").await;
    let mut correcting = lifting.bare.database.pool().begin().await.unwrap();
    corrected(&mut correcting).await.unwrap();
    correcting.commit().await.unwrap();

    let ended = lifting
        .instance
        .store()
        .finish(&claim, &read)
        .await
        .unwrap();

    assert_eq!(
        ended,
        Ended::Kept(RunOutcome::Completed, ControlResult::Pass)
    );
    assert_eq!(
        lifting.receipt("lift-1").await,
        ("STALE_EVIDENCE".to_owned(), Some(claim.run_id))
    );
    assert_eq!(lifting.bare.open_blocks().await, ["LEDGER"]);
    let (status, refused) = lifting.lift(block, "lift-1").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["error"], "STALE_EVIDENCE");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_read_for_a_lift_lifts_nothing_in_another_incarnation_even_at_the_same_revision() {
    let (lifting, block) = Lifting::with_a_mismatch_found().await;
    lifting.sql(BALANCED_AGAIN).await;
    assert_eq!(lifting.asked(block, "lift-1").await, LiftAsked::ToRead);
    let (claim, read) = lifting.read_for(block, "lift-1").await;
    lifting
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;

    lifting
        .instance
        .store()
        .finish(&claim, &read)
        .await
        .unwrap();

    assert_eq!(lifting.receipt("lift-1").await.0, "STALE_EVIDENCE");
    assert_eq!(lifting.bare.open_blocks().await, ["LEDGER"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_of_an_algorithm_the_control_does_not_accept_neither_lifts_nor_closes_a_gap_nor_opens_the_gate()
 {
    let (lifting, block) = Lifting::with_a_mismatch_found().await;
    let store = lifting.instance.store();
    let scheduled = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    store.not_read(&scheduled, &unread()).await.unwrap();
    lifting.bare.a_gap_left_by_0_23_0(scheduled.run_id).await;
    lifting.sql(BALANCED_AGAIN).await;
    lifting
        .sql("UPDATE payout_control SET algorithm_version = algorithm_version + 1")
        .await;

    let (status, refused) = lifting.lift(block, "lift-1").await;
    lifting.reconciled().await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "RECONCILIATION_ALGORITHM_NOT_SUPPORTED");
    assert_eq!(lifting.bare.open_blocks().await, ["EVIDENCE_GAP", "LEDGER"]);
    lifting
        .sql("UPDATE payout_block SET closed_at = now(), closed_incarnation = opened_incarnation, closed_revision = 1000 WHERE closed_at IS NULL")
        .await;
    lifting.bare.enforce(60).await;
    assert_eq!(
        lifting.bare.gate().await,
        PayoutGate::Blocked(PayoutBlockedBy::EvidenceTooOld)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_control_accepts_the_algorithm_this_release_reconciles_with() {
    let bare = Bare::start().await;

    let accepted = bare
        .scalar("SELECT algorithm_version::bigint FROM payout_control")
        .await;

    assert_eq!(accepted, i64::from(RECONCILIATION_ALGORITHM));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_by_reconciliation_is_refused_for_a_block_that_is_not_of_the_ledger_or_does_not_exist_and_reads_nothing()
 {
    let lifting = Lifting::of(Bare::start().await).await;
    let store = lifting.instance.store();
    let scheduled = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    store.not_read(&scheduled, &unread()).await.unwrap();
    lifting.bare.a_gap_left_by_0_23_0(scheduled.run_id).await;
    let gap = lifting.block_of("EVIDENCE_GAP").await;
    let runs = lifting.runs().await;

    let (status, not_of_the_ledger) = lifting.lift(gap, "lift-1").await;
    let (missing, not_found) = lifting.lift(gap + 100, "lift-2").await;

    assert_eq!(status, StatusCode::CONFLICT, "{not_of_the_ledger}");
    assert_eq!(not_of_the_ledger["error"], "PAYOUT_BLOCK_NOT_OF_THE_LEDGER");
    assert_eq!(missing, StatusCode::NOT_FOUND, "{not_found}");
    assert_eq!(not_found["error"], "PAYOUT_BLOCK_NOT_FOUND");
    assert_eq!(lifting.runs().await, runs);
    assert_eq!(lifting.bare.open_blocks().await, ["EVIDENCE_GAP"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_of_an_empty_ledger_is_no_proof_that_lifts_a_block_of_the_ledger() {
    let lifting = Lifting::of(Bare::start().await).await;
    lifting
        .sql(
            "INSERT INTO payout_block (scope, cause, opened_incarnation, opened_at, opened_revision, \
               last_observed_incarnation, last_observed_revision) \
             SELECT 'GLOBAL', 'LEDGER', incarnation, now(), revision, incarnation, revision FROM payout_control",
        )
        .await;
    let block = lifting.block_of("LEDGER").await;

    let (status, refused) = lifting.lift(block, "lift-1").await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "RECONCILIATION_NOT_A_PROOF");
    assert_eq!(lifting.bare.open_blocks().await, ["LEDGER"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_whose_read_never_ended_is_answered_as_not_ended_then_given_up_and_its_late_read_lifts_nothing()
 {
    let (lifting, block) = Lifting::with_a_mismatch_found().await;
    lifting.sql(BALANCED_AGAIN).await;
    assert_eq!(lifting.asked(block, "lift-1").await, LiftAsked::ToRead);
    let (claim, read) = lifting.read_for(block, "lift-1").await;

    let (status, waiting) = lifting.lift(block, "lift-1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{waiting}");
    assert_eq!(waiting["error"], "PAYOUT_LIFT_NOT_ENDED");
    lifting
        .sql("UPDATE payout_control_command SET answered_at = answered_at - interval '2 minutes'")
        .await;
    let (status, given_up) = lifting.lift(block, "lift-1").await;
    lifting
        .instance
        .store()
        .finish(&claim, &read)
        .await
        .unwrap();

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{given_up}");
    assert_eq!(given_up["error"], "LEDGER_NOT_READ_FOR_THE_LIFT");
    assert_eq!(
        lifting.receipt("lift-1").await,
        ("NOT_READ".to_owned(), None)
    );
    assert_eq!(lifting.bare.open_blocks().await, ["LEDGER"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_lift_while_one_reads_the_ledger_on_the_instance_is_told_to_come_back_and_leaves_no_record()
 {
    let (lifting, block) = Lifting::with_a_mismatch_found().await;
    let seat = lifting.instance.lift_seat().unwrap();
    let runs = lifting.runs().await;

    let (status, refused) = lifting.lift(block, "lift-1").await;

    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_LIFT_IN_PROGRESS");
    assert_eq!(lifting.runs().await, runs);
    let kept: i64 = lifting
        .bare
        .scalar("SELECT count(*) FROM payout_control_command")
        .await;
    assert_eq!(kept, 0);
    drop(seat);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_metrics_show_the_open_blocks_the_age_of_the_evidence_and_how_a_lift_was_answered() {
    let bare = Bare::holding(LOPSIDED).await;
    let metrics = Metrics::default();
    let instance = bare.instance_measured(
        "measured",
        timing(Duration::from_secs(5)),
        &metrics,
        Arc::default(),
    );
    let address = serve(payout_ledger_lift_routes(instance.clone())).await;
    let lifting = Lifting {
        bare,
        instance,
        address,
        client: reqwest::Client::new(),
    };
    lifting.reconciled().await;
    let block = lifting.block_of("LEDGER").await;
    let (status, _) = lifting.lift(block, "lift-1").await;
    assert_eq!(status, StatusCode::CONFLICT);

    lifting.instance.recount().await.unwrap();
    let text = metrics.encode();

    assert!(
        text.contains("jaypay_payout_blocks_open{cause=\"LEDGER\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("jaypay_payout_block_oldest_age_seconds{cause=\"LEDGER\"}"),
        "{text}"
    );
    assert!(
        text.contains("jaypay_payout_ledger_lifts_total{outcome=\"MISMATCH_FOUND\"} 1"),
        "{text}"
    );
    assert_eq!(value(&text, "jaypay_payout_control_enforced"), Some(1.0));
    assert_eq!(value(&text, "jaypay_payout_runs_past_their_deadline"), None);
    assert!(value(&text, "jaypay_payout_evidence_age_seconds").is_some());
    assert!(
        text.contains("jaypay_payout_gate_answers_total{answer=\"not_read\"}"),
        "{text}"
    );
    assert!(
        text.contains("jaypay_payout_gate_wait_seconds_bucket"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_kept_twice_is_one_observation_of_the_block_of_the_ledger() {
    let bare = Bare::holding(LOPSIDED).await;
    let instance = bare.instance("twice", timing(Duration::from_secs(5)));
    let store = instance.store();
    let claim = store.start(Duration::from_secs(5)).await.unwrap();
    let read = store.read(&claim).await.unwrap();
    store.finish(&claim, &read).await.unwrap();

    let again = store.finish(&claim, &read).await;

    assert!(again.is_err());
    assert_eq!(
        bare.block_events().await,
        [(
            "LEDGER".to_owned(),
            "OPENED".to_owned(),
            claim.run_id,
            AT_ITS_BIRTH + 1
        )]
    );
    assert_eq!(bare.revision().await, AT_ITS_BIRTH + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mismatch_read_before_a_newer_clean_run_still_opens_the_block_of_the_ledger() {
    let bare = Bare::holding(LOPSIDED).await;
    let instance = bare.instance("older", timing(Duration::from_secs(5)));
    let store = instance.store();
    let older = store.start(Duration::from_secs(5)).await.unwrap();
    let found = store.read(&older).await.unwrap();
    sqlx::raw_sql(BALANCED_AGAIN)
        .execute(bare.postgres.owner().await.pool())
        .await
        .unwrap();
    let newer = store.start(Duration::from_secs(5)).await.unwrap();
    let clean = store.read(&newer).await.unwrap();
    assert_eq!(
        store.finish(&newer, &clean).await.unwrap(),
        Ended::Kept(RunOutcome::Completed, ControlResult::Pass)
    );

    let ended = store.finish(&older, &found).await.unwrap();

    assert_eq!(
        ended,
        Ended::Kept(RunOutcome::Completed, ControlResult::Mismatch)
    );
    assert_eq!(bare.open_blocks().await, ["LEDGER"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_complete_read_of_an_empty_ledger_closes_an_evidence_gap() {
    let bare = Bare::start().await;
    let instance = bare.instance("empty", timing(Duration::from_secs(5)));
    let store = instance.store();
    let scheduled = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    store.not_read(&scheduled, &unread()).await.unwrap();
    bare.a_gap_left_by_0_23_0(scheduled.run_id).await;
    assert_eq!(bare.open_blocks().await, ["EVIDENCE_GAP"]);

    let asked = store.start(Duration::from_secs(5)).await.unwrap();
    let read = store.read(&asked).await.unwrap();
    let ended = store.finish(&asked, &read).await.unwrap();

    assert_eq!(
        ended,
        Ended::Kept(RunOutcome::Completed, ControlResult::NotApplicable)
    );
    assert_eq!(bare.open_blocks().await, [] as [String; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn while_the_row_of_the_control_is_missing_a_run_still_ends_and_no_block_is_written() {
    let bare = Bare::holding(LOPSIDED).await;
    sqlx::raw_sql("DELETE FROM payout_control")
        .execute(bare.postgres.owner().await.pool())
        .await
        .unwrap();
    let instance = bare.instance("no-row", timing(Duration::from_secs(5)));
    let store = instance.store();

    let found = store.start(Duration::from_secs(5)).await.unwrap();
    let read = store.read(&found).await.unwrap();
    let ended = store.finish(&found, &read).await.unwrap();
    let scheduled = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    let read = store.read(&scheduled).await.unwrap();
    let scheduled = store.finish(&scheduled, &read).await.unwrap();
    let asked = store.start(Duration::from_secs(5)).await.unwrap();
    let failed = store.not_read(&asked, &unread()).await.unwrap();
    let left = store.start(Duration::from_secs(5)).await.unwrap();
    bare.overdue(left.run_id).await;
    let swept = store.sweep(Duration::from_millis(200)).await.unwrap();

    assert_eq!(
        ended,
        Ended::Kept(RunOutcome::Completed, ControlResult::Mismatch)
    );
    assert_eq!(scheduled, ended);
    assert_eq!(
        failed,
        Ended::Kept(RunOutcome::Failed, ControlResult::Incomplete)
    );
    assert_eq!(swept, 1);
    assert_eq!(bare.open_blocks().await, [] as [String; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_asked_again_while_another_holds_the_control_is_answered_from_what_is_kept() {
    let (lifting, block) = Lifting::with_a_mismatch_found().await;
    assert_eq!(lifting.asked(block, "lift-1").await, LiftAsked::ToRead);
    lifting
        .sql("UPDATE payout_control_command SET answered_at = answered_at - interval '2 minutes'")
        .await;
    let mut holder = PgConnection::connect(&lifting.bare.postgres.owner_url)
        .await
        .unwrap();
    sqlx::raw_sql("BEGIN; SELECT 1 FROM payout_control FOR UPDATE")
        .execute(&mut holder)
        .await
        .unwrap();

    let (status, waiting) = lifting.lift(block, "lift-1").await;
    holder.close().await.unwrap();

    assert_eq!(status, StatusCode::CONFLICT, "{waiting}");
    assert_eq!(waiting["error"], "PAYOUT_LIFT_NOT_ENDED");
    assert_eq!(lifting.receipt("lift-1").await.0, "REQUESTED");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_does_not_wait_for_the_control() {
    let bare = Bare::holding(LOPSIDED).await;
    let instance = bare.instance("sweeping", timing(Duration::from_secs(5)));
    let store = instance.store();
    let left = store.start(Duration::from_secs(5)).await.unwrap();
    bare.overdue(left.run_id).await;
    let mut holder = PgConnection::connect(&bare.postgres.owner_url)
        .await
        .unwrap();
    sqlx::raw_sql("BEGIN; SELECT 1 FROM payout_control FOR UPDATE")
        .execute(&mut holder)
        .await
        .unwrap();

    let behind = store.sweep(Duration::from_millis(200)).await;
    holder.close().await.unwrap();
    let after = store.sweep(Duration::from_millis(200)).await;

    assert_eq!(behind, Ok(1));
    assert_eq!(after, Ok(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_that_was_asked_for_and_failed_ends_without_the_control() {
    let bare = Bare::holding(LOPSIDED).await;
    let instance = bare.instance("asked", timing(Duration::from_secs(5)));
    let store = instance.store();
    let claim = store.start(Duration::from_secs(5)).await.unwrap();
    let mut holder = PgConnection::connect(&bare.postgres.owner_url)
        .await
        .unwrap();
    sqlx::raw_sql("BEGIN; SELECT 1 FROM payout_control FOR UPDATE")
        .execute(&mut holder)
        .await
        .unwrap();

    let ended = store.not_read(&claim, &unread()).await;
    holder.close().await.unwrap();

    assert_eq!(
        ended,
        Ok(Ended::Kept(RunOutcome::Failed, ControlResult::Incomplete))
    );
    assert_eq!(bare.open_blocks().await, [] as [String; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_evidence_gap_of_an_earlier_incarnation_is_closed_by_a_complete_read_of_the_new_one() {
    let bare = Bare::start().await;
    let instance = bare.instance("after-restore", timing(Duration::from_secs(5)));
    let store = instance.store();
    let scheduled = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    store.not_read(&scheduled, &unread()).await.unwrap();
    bare.a_gap_left_by_0_23_0(scheduled.run_id).await;
    sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(bare.postgres.owner().await.pool())
        .await
        .unwrap();
    assert_eq!(bare.open_blocks().await, ["EVIDENCE_GAP"]);

    let asked = store.start(Duration::from_secs(5)).await.unwrap();
    let read = store.read(&asked).await.unwrap();
    store.finish(&asked, &read).await.unwrap();

    assert_eq!(bare.open_blocks().await, [] as [String; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_completed_run_keeps_the_revisions_it_was_published_between() {
    let bare = Bare::holding(LOPSIDED).await;
    let instance = bare.instance("published", timing(Duration::from_secs(5)));
    let store = instance.store();
    let claim = store.start(Duration::from_secs(5)).await.unwrap();
    let read = store.read(&claim).await.unwrap();

    store.finish(&claim, &read).await.unwrap();

    let kept: (Option<i64>, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT observed_revision, revision_before_publication, published_revision \
         FROM ledger_reconciliation_run WHERE run_id = $1",
    )
    .bind(claim.run_id)
    .fetch_one(bare.database.pool())
    .await
    .unwrap();
    assert_eq!(
        kept,
        (
            Some(AT_ITS_BIRTH),
            Some(AT_ITS_BIRTH),
            Some(AT_ITS_BIRTH + 1)
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_passed_keeps_no_scope_that_is_not_clean() {
    let bare = Bare::holding(LOPSIDED).await;
    sqlx::raw_sql(BALANCED_AGAIN)
        .execute(bare.postgres.owner().await.pool())
        .await
        .unwrap();
    bare.completed().await;
    let passed: i64 =
        sqlx::query_scalar("SELECT count(*) FROM ledger_reconciliation_run WHERE result = 'PASS'")
            .fetch_one(bare.database.pool())
            .await
            .unwrap();
    assert_eq!(passed, 1);

    for scope in [Some("MERCHANT_ONLY"), Some("GLOBAL"), None] {
        let refused = sqlx::query("UPDATE ledger_reconciliation_run SET scope = $1")
            .bind(scope)
            .execute(bare.postgres.owner().await.pool())
            .await;

        assert!(
            refused.is_err(),
            "the scope {scope:?} was kept on a run that passed"
        );
    }
}

const PROCESS: &str = "a_ledger_process_that_a_test_ends";
const A_LIFT_ENDS_WITHIN: Duration = Duration::from_secs(90);

#[tokio::test(flavor = "multi_thread")]
#[ignore = "started and ended by the test of a ledger process that ends"]
async fn a_ledger_process_that_a_test_ends() {
    let database = Database::connect(
        &asked(DATABASE_OF_THE_PROCESS, String::new()),
        None,
        &Metrics::default(),
    )
    .await
    .unwrap();
    let instance = Arc::new(money_service::reconciliations(
        &database,
        &settings(Arc::default()),
        &Metrics::default(),
        "ended",
        2,
        timing(Duration::from_secs(5)),
    ));
    let lifts = serve(replying_as_the_process(payout_ledger_lift_routes(instance))).await;
    serves_until_it_is_killed(&[lifts]).await;
}

async fn lifted(lifting: &Lifting, block: i64, before: i64) -> Vec<i64> {
    vec![
        sqlx::query_scalar(
            "SELECT count(*) FROM payout_block WHERE block_id = $1 AND closed_at IS NOT NULL",
        )
        .bind(block)
        .fetch_one(lifting.bare.database.pool())
        .await
        .unwrap(),
        lifting
            .bare
            .scalar("SELECT count(*) FROM payout_block_event WHERE kind = 'LIFTED'")
            .await,
        lifting.bare.revision().await - before,
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ledger_process_ended_around_a_lift_by_reconciliation_leaves_the_block_closed_once_or_open()
 {
    let ends: usize = asked("PAYOUT_PROCESS_ENDS", 1);
    for nth in 0..ends {
        let boundary = Boundary::of_the(nth);
        let (lifting, block) = Lifting::with_a_mismatch_found().await;
        lifting.sql(BALANCED_AGAIN).await;
        let before = lifting.bare.revision().await;
        let postgres = &lifting.bare.postgres;
        let paused = Paused::on(
            &postgres.owner().await,
            &postgres.owner_url,
            "payout_block",
            "UPDATE",
            boundary,
        )
        .await;
        let process = Process::started(PROCESS, &postgres.url, boundary).await;
        let reply = tokio::spawn(
            lifting
                .lift_asked_of(&process.serves[0], block, "lift-1", "lee")
                .send(),
        );
        match paused {
            Some(paused) => {
                let session = paused.reached().await;
                process.killed().await;
                paused.lifted_until_the_session_is_gone(session).await;
            }
            None => {
                timeout(COMMITS_WITHIN, async {
                    while once_or_never(&lifted(&lifting, block, before).await) != Ok(true) {
                        sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("the process did not commit");
                process.killed().await;
            }
        }
        let reply_lost = reply.await.unwrap().is_err();
        let after = lifted(&lifting, block, before).await;
        let sent_again = Instant::now();
        let (mut again, mut answer) = lifting.lift(block, "lift-1").await;
        let mut not_ended = 0;
        while answer["error"] == "PAYOUT_LIFT_NOT_ENDED"
            && sent_again.elapsed() < A_LIFT_ENDS_WITHIN
        {
            not_ended += 1;
            sleep(Duration::from_millis(100)).await;
            (again, answer) = lifting.lift(block, "lift-1").await;
        }
        let answered_after = sent_again.elapsed();
        let given_up = answer["error"] == "LEDGER_NOT_READ_FOR_THE_LIFT";
        if given_up {
            (again, answer) = lifting.lift(block, "lift-2").await;
        }
        let then = lifted(&lifting, block, before).await;
        println!(
            "measured end of a process: commit=lift boundary={boundary:?} reply_lost={reply_lost} \
             after_the_end={after:?} not_ended={not_ended} answered_after={:.3}s given_up={given_up} \
             lifted_at_last={again} then={then:?}",
            answered_after.as_secs_f64()
        );
        assert!(reply_lost);
        let kept = once_or_never(&after);
        match boundary {
            Boundary::Before => assert_eq!(kept, Ok(false)),
            Boundary::Committed => assert_eq!(kept, Ok(true)),
            Boundary::InCommit => assert!(kept.is_ok(), "{kept:?}"),
        }
        assert_eq!(again, StatusCode::OK, "{answer}");
        assert_eq!(once_or_never(&then), Ok(true));
        assert_eq!(lifting.bare.open_blocks().await, [] as [String; 0]);
    }
}
