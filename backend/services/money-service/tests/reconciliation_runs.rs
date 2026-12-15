mod support;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use jaypay_common::{database::Database, http_client::Url, metrics::Metrics};
use money_service::{
    DEADLINE_ATTEMPTS, Reconciliations, Settings,
    adapter::web::reconciliation_routes,
    application::{Ended, ReconciliationBooks, ReconciliationTiming, SlotRun, Unread},
    domain::{ControlResult, RunOutcome},
    failpoints::{
        FailPointRegistry, RECONCILE_AFTER_CLAIM, RECONCILE_AFTER_READ, RECONCILE_BEFORE_COMMIT,
    },
};
use reqwest::StatusCode;
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use support::{
    APPROVAL_WAITS_AT_MOST, Money, NOWHERE, Postgres, RECHARGE_TIMING, TEST_TIMEOUT,
    WarningsOnFailure, new_request_id, owner_tiers, serve,
};
use tokio::time::sleep;

const AN_HOUR: Duration = Duration::from_secs(60 * 60);
const RECONCILIATION_CONNECTIONS: &str = "SELECT count(*) FROM pg_stat_activity \
    WHERE application_name = 'money-service-reconciliation' AND state <> 'idle'";
const OPEN_RECONCILIATION_TRANSACTIONS: &str = "SELECT count(*) FROM pg_stat_activity \
    WHERE application_name = 'money-service-reconciliation' AND state LIKE 'idle in transaction%'";

fn timing(budget: Duration) -> ReconciliationTiming {
    ReconciliationTiming {
        every: AN_HOUR,
        scheduled_budget: budget,
        on_demand_budget: budget,
        abandoned_after: Duration::from_millis(200),
    }
}

fn settings(failpoints: Arc<FailPointRegistry>) -> Settings {
    Settings {
        membership: Url::parse(NOWHERE).unwrap(),
        banking: Url::parse(NOWHERE).unwrap(),
        request_timeout: TEST_TIMEOUT,
        recharge: RECHARGE_TIMING,
        deadline_attempts: DEADLINE_ATTEMPTS,
        tiers: owner_tiers(),
        approval_waits_at_most: APPROVAL_WAITS_AT_MOST,
        holds_open: true,
        top_ups_open: true,
        starts_top_ups: true,
        failpoints,
    }
}

struct Bare {
    _warnings: WarningsOnFailure,
    postgres: Postgres,
    database: Database,
}

impl Bare {
    async fn start() -> Self {
        let warnings = WarningsOnFailure::default();
        let postgres = Postgres::start().await;
        let database = postgres.database().await;
        database.migrate(postgres.migrations()).await.unwrap();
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

    async fn lock_the_ledger(&self) -> PgConnection {
        let mut locker = PgConnection::connect(&self.postgres.url).await.unwrap();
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
    let response = reqwest::get(format!("http://{address}{path}"))
        .await
        .unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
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
    .execute(bare.database.pool())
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
    ran.sort_by_key(|run| matches!(run, SlotRun::ClaimedElsewhere));

    assert_eq!(
        ran,
        [
            SlotRun::Ended(Ended::Kept(
                RunOutcome::Completed,
                ControlResult::NotApplicable
            )),
            SlotRun::ClaimedElsewhere,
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
    let slot = tokio::spawn({
        let reconciliations = reconciliations.clone();
        async move { reconciliations.run_slot().await }
    });
    let waiting_until = Instant::now() + Duration::from_secs(3);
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
    assert_eq!(ran, SlotRun::ClaimedElsewhere);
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
    let mut locker = PgConnection::connect(&service.postgres.url).await.unwrap();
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
    .execute(bare.database.pool())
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
    .execute(bare.database.pool())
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
    .execute(bare.database.pool())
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
    .execute(bare.database.pool())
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
    let mut locker = PgConnection::connect(&service.postgres.url).await.unwrap();
    sqlx::raw_sql("BEGIN; LOCK TABLE ledger_line IN ACCESS EXCLUSIVE MODE")
        .execute(&mut locker)
        .await
        .unwrap();

    let (status, body) = service.get("/ledger/reconciliation").await;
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

    let (status, read) = service.get("/ledger/reconciliation").await;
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
