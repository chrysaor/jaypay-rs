mod support;

use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use jaypay_common::{database::Database, metrics::Metrics};
use money_service::{
    Reconciliations,
    adapter::{
        metrics::{LedgerGauges, ReconciliationMetrics},
        reconciliation::{PgReconciliations, reconciliation_pool},
        web::reconciliation_routes,
    },
    application::{AskedReads, Ended, ReconciliationTiming},
    domain::{ControlResult, RunOutcome},
    failpoints::{FailPointRegistry, RECONCILE_AFTER_READ},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use support::{ASKED_AT_ONCE, Postgres, WarningsOnFailure, serve};
use tokio::{task::JoinHandle, time::sleep};

const SHARED: &str = "/ledger/reconciliation";
const STRICT: &str = "/ledger/reconciliation?freshness=strict";
const LONG_ENOUGH: Duration = Duration::from_secs(5);

const BALANCED_IN_WON: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('opening', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('opening', 'BANK', '', 1000, 'KRW'), ('opening', 'FEE_REVENUE', '', -1000, 'KRW')";

const EVERY_FIELD_FILLED: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES \
  ('hollow-1', now()), ('hollow-2', now()), ('lopsided-1', now()), ('lopsided-2', now()), \
  ('dollars-1', now()), ('odd', now()), ('to-claim', now() - interval '1 hour'), \
  ('to-confirm', now() - interval '2 hours'), ('held', now() - interval '3 hours'), \
  ('ahead', now()), ('owed', now()), ('written-off', now()), ('adjusted', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('lopsided-1', 'BANK', '', 1, 'KRW'), ('lopsided-2', 'BANK', '', 2, 'KRW'), \
  ('dollars-1', 'BANK', '', 4, 'USD'), ('dollars-1', 'WALLET', '5', -3, 'USD'), \
  ('odd', 'MYSTERY', '', 40, 'KRW'), ('odd', 'RIDDLE', '9', -42, 'KRW'), \
  ('to-claim', 'DIRECT_TOP_UP_CLEARING', 'top-up:1', 11, 'KRW'), ('to-claim', 'WALLET', '1', -11, 'KRW'), \
  ('to-confirm', 'MERCHANT_PAYABLES', '12', 13, 'KRW'), ('to-confirm', 'BANK_TRANSFER_CLEARING', 'payout:1', -13, 'KRW'), \
  ('held', 'BANK', '', 17, 'KRW'), ('held', 'RECHARGE_SUSPENSE', 'recharge:1', -17, 'KRW'), \
  ('ahead', 'PAID_AHEAD_OF_BANK', '', 19, 'KRW'), ('ahead', 'WALLET', '2', -19, 'KRW'), \
  ('owed', 'MERCHANT_RECEIVABLES', '11', 23, 'KRW'), ('owed', 'WALLET', '3', -23, 'KRW'), \
  ('written-off', 'MERCHANT_WRITE_OFF_EXPENSE', '11', 29, 'KRW'), ('written-off', 'FEE_REVENUE', '', -29, 'KRW'), \
  ('adjusted', 'ADJUSTMENTS', '', 31, 'KRW'), ('adjusted', 'FEE_REVENUE', '', -31, 'KRW'); \
INSERT INTO wallet (balance, membership_id, aggregate_identifier, reserved) VALUES \
  (10, 1, 'wallet-1', 0), (20, 2, 'wallet-2', 5), (30, 10, 'wallet-10', 0), (40, 4, 'wallet-4', 6); \
INSERT INTO account_balance (account_type, account_owner, currency, booked, reserved) VALUES \
  ('MERCHANT_PAYABLES', '11', 'KRW', 70, 3), ('MERCHANT_PAYABLES', '12', 'KRW', 80, 0), \
  ('MERCHANT_PAYABLES', '12', 'USD', 90, 0)";

const PASSES_WITH_EVERY_BALANCE: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES \
  ('topped', now()), ('dollars', now()), ('paid', now()), ('to-claim', now() - interval '1 hour'), \
  ('to-confirm', now() - interval '2 hours'), ('held', now() - interval '3 hours'), \
  ('ahead', now()), ('owed', now()), ('written-off', now()), ('adjusted', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('topped', 'BANK', '', 1000, 'KRW'), ('topped', 'WALLET', '1', -1000, 'KRW'), \
  ('dollars', 'BANK', '', 40, 'USD'), ('dollars', 'WALLET', '5', -40, 'USD'), \
  ('paid', 'WALLET', '1', 300, 'KRW'), ('paid', 'MERCHANT_PAYABLES', '12', -300, 'KRW'), \
  ('to-claim', 'DIRECT_TOP_UP_CLEARING', 'top-up:1', 11, 'KRW'), ('to-claim', 'WALLET', '1', -11, 'KRW'), \
  ('to-confirm', 'MERCHANT_PAYABLES', '12', 13, 'KRW'), ('to-confirm', 'BANK_TRANSFER_CLEARING', 'payout:1', -13, 'KRW'), \
  ('held', 'BANK', '', 17, 'KRW'), ('held', 'RECHARGE_SUSPENSE', 'recharge:1', -17, 'KRW'), \
  ('ahead', 'PAID_AHEAD_OF_BANK', '', 19, 'KRW'), ('ahead', 'WALLET', '2', -19, 'KRW'), \
  ('owed', 'MERCHANT_RECEIVABLES', '11', 23, 'KRW'), ('owed', 'WALLET', '3', -23, 'KRW'), \
  ('written-off', 'MERCHANT_WRITE_OFF_EXPENSE', '11', 29, 'KRW'), ('written-off', 'FEE_REVENUE', '', -29, 'KRW'), \
  ('adjusted', 'ADJUSTMENTS', '', 31, 'KRW'), ('adjusted', 'FEE_REVENUE', '', -31, 'KRW'); \
INSERT INTO wallet (balance, membership_id, aggregate_identifier, currency) VALUES \
  (711, 1, 'wallet-1', 'KRW'), (19, 2, 'wallet-2', 'KRW'), (23, 3, 'wallet-3', 'KRW'), (40, 5, 'wallet-5', 'USD'); \
INSERT INTO account_balance (account_type, account_owner, currency, booked) VALUES \
  ('MERCHANT_PAYABLES', '12', 'KRW', 287); \
INSERT INTO bank_claim (debit_request_id, refund_request_id, membership_id, amount, status) VALUES \
  ('debit-1', 'refund-1', '2', 19, 'OPEN')";

const THE_BANK_OWES_LESS: &str = "UPDATE bank_claim SET amount = 12";

const A_WALLET_RESERVES_WITHOUT_A_HOLD: &str =
    "UPDATE wallet SET reserved = 5 WHERE membership_id = 1";

const MERCHANTS_DIFFER_AND_NOTHING_ELSE: &str = "\
INSERT INTO account_balance (account_type, account_owner, currency, booked, reserved) VALUES \
  ('MERCHANT_PAYABLES', '9', 'KRW', 300, 0), ('MERCHANT_PAYABLES', '10', 'KRW', 70, 3), \
  ('MERCHANT_PAYABLES', '9', 'USD', 5, 0)";

const A_READING_OF_ANOTHER_INSTANCE: &str = "\
INSERT INTO ledger_reconciliation_run (reason, algorithm_version, instance, outcome, started_at, deadline_at) \
VALUES ('ON_DEMAND', 3, 'another', 'RUNNING', clock_timestamp(), clock_timestamp() + make_interval(secs => $1)) \
RETURNING run_id";

const THE_READING_OF_ANOTHER_INSTANCE_PASSES: &str = "\
UPDATE ledger_reconciliation_run run SET outcome = 'COMPLETED', result = passed.result, scope = passed.scope, \
  merchant_overflow = passed.merchant_overflow, merchant_differences = passed.merchant_differences, \
  read_at = run.started_at, snapshot_xmin = passed.snapshot_xmin, ended_at = clock_timestamp(), \
  entries_counted = passed.entries_counted, lines_counted = passed.lines_counted, \
  wallet_balances = passed.wallet_balances, bank_claims = passed.bank_claims, \
  observed_incarnation = passed.observed_incarnation, observed_revision = passed.observed_revision \
FROM ledger_reconciliation_run passed WHERE run.instance = 'another' AND passed.instance = 'before'";

const READINGS_AT_THE_SAME_TIME: &str = "\
SELECT count(*) FROM ledger_reconciliation_run one JOIN ledger_reconciliation_run next \
  ON next.run_id > one.run_id AND next.started_at < one.ended_at";

const READS_WAITING_ON_THE_LEDGER: &str = "SELECT count(*) FROM pg_stat_activity \
    WHERE application_name = 'money-service-reconciliation' AND wait_event_type = 'Lock'";

fn timing(budget: Duration) -> ReconciliationTiming {
    ReconciliationTiming {
        every: Duration::from_secs(60 * 60),
        scheduled_budget: budget,
        on_demand_budget: budget,
        abandoned_after: Duration::from_millis(200),
        asked: ASKED_AT_ONCE,
    }
}

struct Instance {
    reconciliations: Arc<Reconciliations>,
    metrics: Metrics,
    address: SocketAddr,
    _database: Database,
}

impl Instance {
    fn asks(&self, path: &'static str) -> JoinHandle<(StatusCode, Value)> {
        self.sends(path, None)
    }

    fn asks_within(&self, path: &'static str, waits: Duration) -> JoinHandle<(StatusCode, Value)> {
        self.sends(path, Some(waits))
    }

    fn sends(
        &self,
        path: &'static str,
        waits: Option<Duration>,
    ) -> JoinHandle<(StatusCode, Value)> {
        let address = self.address;
        tokio::spawn(async move {
            let mut request = reqwest::Client::new()
                .get(format!("http://{address}{path}"))
                .header("x-jaypay-service", "payment-service");
            if let Some(waits) = waits {
                request = request.header("x-jaypay-deadline-ms", waits.as_millis().to_string());
            }
            let answer = request.send().await.unwrap();
            (answer.status(), answer.json().await.unwrap_or(Value::Null))
        })
    }

    async fn answered(&self, path: &'static str) -> Value {
        let (status, body) = self.asks(path).await.unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

struct Ledger {
    _warnings: WarningsOnFailure,
    postgres: Postgres,
    database: Database,
    owner: Database,
}

impl Ledger {
    async fn holding(sql: &'static str) -> Self {
        let warnings = WarningsOnFailure::default();
        let postgres = Postgres::start().await;
        let database = postgres.database().await;
        let owner = postgres.owner().await;
        sqlx::raw_sql(sql).execute(owner.pool()).await.unwrap();
        Self {
            _warnings: warnings,
            postgres,
            database,
            owner,
        }
    }

    async fn instance(&self, name: &str) -> Instance {
        self.instance_with(name, timing(LONG_ENOUGH), Arc::default())
            .await
    }

    async fn instance_with(
        &self,
        name: &str,
        timing: ReconciliationTiming,
        failpoints: Arc<FailPointRegistry>,
    ) -> Instance {
        let database = self.postgres.database().await;
        let metrics = Metrics::default();
        let reconciliations = Arc::new(
            Reconciliations::new(
                PgReconciliations::new(
                    database.pool().clone(),
                    reconciliation_pool(&database, 3),
                    name,
                    LedgerGauges::new(&metrics),
                    ReconciliationMetrics::new(&metrics),
                    crate::support::business_zone(),
                )
                .with_failpoints(failpoints.clone()),
                timing,
            )
            .with_failpoints(failpoints),
        );
        Instance {
            address: serve(reconciliation_routes(reconciliations.clone())).await,
            reconciliations,
            metrics,
            _database: database,
        }
    }

    async fn sql(&self, sql: &'static str) {
        sqlx::raw_sql(sql).execute(self.owner.pool()).await.unwrap();
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn runs(&self) -> i64 {
        self.count("SELECT count(*) FROM ledger_reconciliation_run")
            .await
    }

    async fn outcome(&self, run_id: i64) -> String {
        sqlx::query_scalar("SELECT outcome FROM ledger_reconciliation_run WHERE run_id = $1")
            .bind(run_id)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn run_of(&self, instance: &str) -> i64 {
        sqlx::query_scalar("SELECT run_id FROM ledger_reconciliation_run WHERE instance = $1")
            .bind(instance)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn read_by_another_instance_for(&self, seconds: f64) -> i64 {
        sqlx::query_scalar(A_READING_OF_ANOTHER_INSTANCE)
            .bind(seconds)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn ended(&self, seconds_ago: f64) {
        sqlx::query(
            "UPDATE ledger_reconciliation_run run SET started_at = started_at - gone, read_at = read_at - gone, \
               deadline_at = deadline_at - gone, ended_at = ended_at - gone \
             FROM (SELECT run_id, ended_at - (clock_timestamp() - make_interval(secs => $1)) AS gone \
                   FROM ledger_reconciliation_run) moved WHERE moved.run_id = run.run_id",
        )
        .bind(seconds_ago)
        .execute(self.owner.pool())
        .await
        .unwrap();
    }

    async fn locked(&self) -> PgConnection {
        locked(&self.postgres.owner_url).await
    }

    fn locks_next(&self) -> JoinHandle<PgConnection> {
        let owner_url = self.postgres.owner_url.clone();
        tokio::spawn(async move { locked(&owner_url).await })
    }

    async fn a_read_waits_on_the_lock(&self) {
        let until = Instant::now() + LONG_ENOUGH;
        while self.count(READS_WAITING_ON_THE_LEDGER).await == 0 {
            assert!(Instant::now() < until, "no read waits on the ledger");
            sleep(Duration::from_millis(20)).await;
        }
    }
}

async fn locked(owner_url: &str) -> PgConnection {
    let mut locker = PgConnection::connect(owner_url).await.unwrap();
    sqlx::raw_sql("BEGIN; LOCK TABLE ledger_line IN ACCESS EXCLUSIVE MODE")
        .execute(&mut locker)
        .await
        .unwrap();
    locker
}

fn found(answer: &Value) -> Value {
    answer["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["invariant"].clone())
        .collect()
}

fn without_freshness(mut answer: Value) -> Value {
    answer.as_object_mut().unwrap().remove("freshness");
    answer
}

#[tokio::test(flavor = "multi_thread")]
async fn fifty_requests_at_once_to_each_of_two_instances_keep_one_run_and_get_one_answer() {
    let ledger = Ledger::holding(PASSES_WITH_EVERY_BALANCE).await;
    let instances = [
        ledger.instance("first").await,
        ledger.instance("second").await,
    ];
    let locker = ledger.locked().await;

    let asked: Vec<_> = (0..50)
        .flat_map(|_| instances.iter().map(|instance| instance.asks(SHARED)))
        .collect();
    ledger.a_read_waits_on_the_lock().await;
    sleep(Duration::from_millis(500)).await;
    locker.close().await.unwrap();
    let mut answers = Vec::new();
    for answer in asked {
        let (status, body) = answer.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
        answers.push(body);
    }

    assert_eq!(answers.len(), 100);
    assert_eq!(ledger.runs().await, 1);
    for answer in &answers {
        assert_eq!(answer, &answers[0]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_asked_at_the_same_moment_again_and_again_never_keep_two_runs() {
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    let instances = [
        ledger.instance("first").await,
        ledger.instance("second").await,
    ];

    for round in 1..=20 {
        ledger.ended(600.0).await;
        let asked: Vec<_> = (0..5)
            .flat_map(|_| instances.iter().map(|instance| instance.asks(SHARED)))
            .collect();
        for answer in asked {
            let (status, body) = answer.await.unwrap();
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        assert_eq!(ledger.runs().await, round);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reading_that_ended_59_seconds_ago_is_shared_and_one_of_61_seconds_ago_is_not() {
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    let reader = ledger.instance("reader").await;
    let other = ledger.instance("other").await;
    let read = reader.answered(STRICT).await;

    let young = loop {
        ledger.ended(59.0).await;
        let asked = Instant::now();
        let answer = other.answered(SHARED).await;
        if asked.elapsed() < Duration::from_millis(700) {
            break answer;
        }
    };
    let runs_while_young = ledger.runs().await;
    ledger.ended(61.0).await;
    let old = other.answered(SHARED).await;

    assert_eq!(young["runId"], read["runId"]);
    assert_eq!(young["freshness"], "SHARED");
    assert_eq!(runs_while_young, 1);
    assert_ne!(old["runId"], read["runId"]);
    assert_eq!(ledger.runs().await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_pass_answers_every_field_as_the_reading_that_passed() {
    for (changed, findings) in [
        ("SELECT 1", json!([])),
        (THE_BANK_OWES_LESS, json!(["BANK_CLAIMS_DIFFER"])),
    ] {
        let ledger = Ledger::holding(PASSES_WITH_EVERY_BALANCE).await;
        ledger.sql(changed).await;
        let reader = ledger.instance("reader").await;
        let other = ledger.instance("other").await;

        let read = reader.answered(STRICT).await;
        let shared = other.answered(SHARED).await;

        assert_eq!(read["result"], "PASS");
        assert_eq!(found(&read), findings);
        for filled in [
            "/bank",
            "/wallets",
            "/merchantPayables",
            "/merchantReceivables",
            "/merchantWriteOffExpense",
            "/feeRevenue",
            "/directTopUpClearing/oldestItemAgeSeconds",
            "/bankTransferClearing/oldestItemAgeSeconds",
            "/rechargeSuspense/oldestItemAgeSeconds",
            "/paidAheadOfBank",
            "/adjustments",
            "/bankClaims",
            "/walletBalances",
        ] {
            assert!(
                read.pointer(filled).unwrap().as_i64().unwrap() > 0,
                "{filled}"
            );
        }
        assert_eq!(without_freshness(shared), without_freshness(read));
        assert_eq!(ledger.runs().await, 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_young_reading_whose_record_cannot_answer_every_field_is_not_shared() {
    for (changed, result, findings) in [
        (
            MERCHANTS_DIFFER_AND_NOTHING_ELSE,
            "MISMATCH",
            json!(["ACCOUNT_BALANCE_DIFFERS", "ACCOUNT_BALANCE_DIFFERS"]),
        ),
        (
            A_WALLET_RESERVES_WITHOUT_A_HOLD,
            "PASS",
            json!(["RESERVED_DIFFERS"]),
        ),
    ] {
        let ledger = Ledger::holding(PASSES_WITH_EVERY_BALANCE).await;
        ledger.sql(changed).await;
        let reader = ledger.instance("reader").await;
        let other = ledger.instance("other").await;

        let young = reader.answered(STRICT).await;
        let asked = other.answered(SHARED).await;

        assert_eq!(young["result"], result);
        assert_eq!(found(&young), findings);
        assert_eq!(asked["runId"], ledger.run_of("other").await);
        assert_eq!(
            asked["mismatchedReserved"], young["mismatchedReserved"],
            "{changed}"
        );
        assert_eq!(
            asked["mismatchedAccountBalances"], young["mismatchedAccountBalances"],
            "{changed}"
        );
        assert_eq!(ledger.runs().await, 2);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_waits_for_no_spacing_hurries_the_one_that_goes_on_to_its_own_reading() {
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    ledger.sql(MERCHANTS_DIFFER_AND_NOTHING_ELSE).await;
    let failpoints = Arc::new(FailPointRegistry::default());
    fail_parallel::cfg(failpoints.clone(), RECONCILE_AFTER_READ, "sleep(3000)").unwrap();
    let reader = ledger
        .instance_with("reader", timing(LONG_ENOUGH), failpoints)
        .await;
    let other = ledger
        .instance_with(
            "other",
            ReconciliationTiming {
                asked: AskedReads {
                    spacing: Duration::from_secs(8),
                    ..ASKED_AT_ONCE
                },
                ..timing(LONG_ENOUGH)
            },
            Arc::default(),
        )
        .await;
    let reading = reader.asks(SHARED);
    while ledger.runs().await == 0 {
        sleep(Duration::from_millis(20)).await;
    }
    let waiting = other.asks_within(SHARED, Duration::from_secs(15));
    sleep(Duration::from_millis(500)).await;
    other.answered(STRICT).await;
    let (read, _) = reading.await.unwrap();
    sleep(Duration::from_millis(500)).await;
    let waited_for_the_spacing = !waiting.is_finished();

    let asked = Instant::now();
    let at_once = other.answered(SHARED).await;
    let took = asked.elapsed();
    let (status, body) = waiting.await.unwrap();

    assert_eq!(read, StatusCode::OK);
    assert!(waited_for_the_spacing);
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["runId"], at_once["runId"]);
    assert_eq!(ledger.runs().await, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_scheduled_reading_of_another_instance_is_shared() {
    let ledger = Ledger::holding(PASSES_WITH_EVERY_BALANCE).await;
    let scheduled = ledger.instance("scheduled").await;
    let other = ledger.instance("other").await;

    let ran = scheduled.reconciliations.run_slot().await.unwrap();
    let shared = other.answered(SHARED).await;

    assert_eq!(
        ran,
        Some(Ended::Kept(RunOutcome::Completed, ControlResult::Pass))
    );
    assert_eq!(shared["runId"], ledger.run_of("scheduled").await);
    assert_eq!(shared["bankClaims"], 19);
    assert_eq!(ledger.runs().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_that_waited_for_a_mismatch_read_one_instance_after_another_and_all_are_answered()
{
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    ledger.sql(MERCHANTS_DIFFER_AND_NOTHING_ELSE).await;
    let instances = [
        ledger.instance("first").await,
        ledger.instance("second").await,
        ledger.instance("third").await,
    ];
    let locker = ledger.locked().await;
    let asked: Vec<_> = (0..20)
        .flat_map(|_| instances.iter().map(|instance| instance.asks(SHARED)))
        .collect();
    ledger.a_read_waits_on_the_lock().await;
    sleep(Duration::from_millis(500)).await;
    let runs_while_waiting = ledger.runs().await;
    locker.close().await.unwrap();

    for answer in asked {
        let (status, body) = answer.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"], "MISMATCH");
        assert_eq!(
            body["mismatchedAccountBalances"].as_array().unwrap().len(),
            3
        );
    }

    assert_eq!(runs_while_waiting, 1);
    assert_eq!(ledger.runs().await, 3);
    assert_eq!(ledger.count(READINGS_AT_THE_SAME_TIME).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_goes_on_to_its_own_reading_still_ends_at_its_own_deadline() {
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    ledger.sql(MERCHANTS_DIFFER_AND_NOTHING_ELSE).await;
    let reader = ledger.instance("reader").await;
    let other = ledger.instance("other").await;
    let locker = ledger.locked().await;
    let reading = reader.asks(SHARED);
    ledger.a_read_waits_on_the_lock().await;
    let asked = Instant::now();
    let waiting = other.asks_within(SHARED, Duration::from_secs(7));
    let next_locker = ledger.locks_next();
    sleep(Duration::from_secs(3)).await;
    locker.close().await.unwrap();
    let (read, _) = reading.await.unwrap();
    let next_locker = next_locker.await.unwrap();

    let (status, body) = waiting.await.unwrap();
    let took = asked.elapsed();
    let begun = ledger.run_of("other").await;
    next_locker.close().await.unwrap();

    assert_eq!(read, StatusCode::OK);
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(took > Duration::from_millis(5500), "{took:?}");
    assert!(took < Duration::from_secs(7), "{took:?}");
    assert!(begun > ledger.run_of("reader").await);
    assert_eq!(ledger.runs().await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_waited_for_a_mismatch_reads_after_the_strict_reading_of_its_instance() {
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    ledger.sql(MERCHANTS_DIFFER_AND_NOTHING_ELSE).await;
    let reader = ledger.instance("reader").await;
    let other = ledger.instance("other").await;
    let locker = ledger.locked().await;
    let reading = reader.asks(SHARED);
    ledger.a_read_waits_on_the_lock().await;
    let waiting = other.asks(SHARED);
    sleep(Duration::from_millis(500)).await;
    let strict = other.asks(STRICT);
    sleep(Duration::from_millis(500)).await;
    locker.close().await.unwrap();

    let mut runs = Vec::new();
    for answer in [reading, strict, waiting] {
        let (status, body) = answer.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
        runs.push(body["runId"].as_i64().unwrap());
    }

    assert!(runs.is_sorted_by(|one, next| one < next), "{runs:?}");
    assert_eq!(ledger.runs().await, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_for_the_reading_of_another_instance_holds_no_transaction_and_no_lock() {
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    let other = ledger.instance("other").await;
    let read = ledger.read_by_another_instance_for(2.0).await;

    let waiting = other.asks(SHARED);
    sleep(Duration::from_millis(500)).await;
    let mut held = 0;
    for _ in 0..20 {
        held += ledger
            .count(
                "SELECT (SELECT count(*) FROM pg_stat_activity \
                         WHERE datname = 'money' AND state LIKE 'idle in transaction%') \
                      + (SELECT count(*) FROM pg_locks WHERE locktype = 'advisory')",
            )
            .await;
        sleep(Duration::from_millis(20)).await;
    }

    assert!(!waiting.is_finished());
    assert_eq!(held, 0);
    assert_eq!(ledger.runs().await, 1);
    assert_eq!(ledger.outcome(read).await, "RUNNING");
    waiting.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_waits_for_a_reading_that_fails_is_answered_and_the_next_one_reads() {
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    let reader = ledger.instance("reader").await;
    let other = ledger.instance("other").await;
    let locker = ledger.locked().await;
    let reading = reader.asks(SHARED);
    ledger.a_read_waits_on_the_lock().await;
    let waiting = other.asks(SHARED);
    sleep(Duration::from_millis(300)).await;

    ledger
        .sql(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
             WHERE application_name = 'money-service-reconciliation' AND wait_event_type = 'Lock'",
        )
        .await;
    let broken = Instant::now();
    let (status, body) = waiting.await.unwrap();
    let took = broken.elapsed();
    reading.await.unwrap();
    locker.close().await.unwrap();
    let next = other.answered(SHARED).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert!(took < Duration::from_secs(2), "{took:?}");
    let failed = ledger.run_of("reader").await;
    assert_eq!(ledger.outcome(failed).await, "FAILED");
    assert_eq!(next["runId"], ledger.run_of("other").await);
    assert_eq!(ledger.runs().await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_waits_for_a_reading_that_times_out_is_answered_and_the_next_one_reads() {
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    let reader = ledger
        .instance_with("reader", timing(Duration::from_secs(2)), Arc::default())
        .await;
    let other = ledger.instance("other").await;
    let locker = ledger.locked().await;
    let reading = reader.asks(SHARED);
    ledger.a_read_waits_on_the_lock().await;

    let asked = Instant::now();
    let (status, body) = other.asks(SHARED).await.unwrap();
    let took = asked.elapsed();
    reading.await.unwrap();
    locker.close().await.unwrap();
    let next = other.answered(SHARED).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], "LEDGER_RECONCILIATION_TIMED_OUT");
    assert!(took < Duration::from_secs(4), "{took:?}");
    assert_eq!(next["runId"], ledger.run_of("other").await);
    assert_eq!(ledger.runs().await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reading_whose_instance_died_is_waited_for_until_its_deadline_and_the_next_request_reads()
{
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    let failpoints = Arc::new(FailPointRegistry::default());
    fail_parallel::cfg(failpoints.clone(), RECONCILE_AFTER_READ, "panic").unwrap();
    let dying = ledger
        .instance_with("dying", timing(Duration::from_secs(2)), failpoints)
        .await;
    let other = ledger.instance("other").await;
    let _ = dying.asks(SHARED).await;
    let dead = ledger.run_of("dying").await;
    let left_behind = ledger.outcome(dead).await;

    let asked = Instant::now();
    let (status, body) = other.asks(SHARED).await.unwrap();
    let took = asked.elapsed();
    sleep(Duration::from_millis(400)).await;
    let next = other.answered(SHARED).await;

    assert_eq!(left_behind, "RUNNING");
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], "LEDGER_RECONCILIATION_TIMED_OUT");
    assert!(took < Duration::from_secs(4), "{took:?}");
    assert_eq!(next["runId"], ledger.run_of("other").await);
    assert_eq!(ledger.outcome(dead).await, "ABANDONED");
    assert_eq!(ledger.runs().await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_strict_request_reads_by_itself_beside_a_young_reading_and_one_of_another_instance() {
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    let instance = ledger.instance("asked").await;
    let young = instance.answered(STRICT).await;

    let strict = instance.answered(STRICT).await;

    assert_ne!(strict["runId"], young["runId"]);
    assert_eq!(strict["freshness"], "STRICT");

    ledger.ended(61.0).await;
    let another = ledger.read_by_another_instance_for(3.0).await;
    let waiting = instance.asks(SHARED);
    sleep(Duration::from_millis(500)).await;
    let asked = Instant::now();
    let beside = instance.answered(STRICT).await;
    let took = asked.elapsed();

    assert!(!waiting.is_finished());
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert!(beside["runId"].as_i64().unwrap() > another);
    assert_eq!(ledger.runs().await, 4);
    let (status, body) = waiting.await.unwrap();
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_young_reading_is_shared_while_the_spacing_keeps_the_next_read_waiting() {
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    let instance = ledger
        .instance_with(
            "spaced",
            ReconciliationTiming {
                asked: AskedReads {
                    spacing: Duration::from_secs(12),
                    ..ASKED_AT_ONCE
                },
                ..timing(LONG_ENOUGH)
            },
            Arc::default(),
        )
        .await;
    let read = instance.answered(STRICT).await;

    let shared = reqwest::Client::new()
        .get(format!("http://{}{SHARED}", instance.address))
        .header("x-jaypay-staff", "kim")
        .send()
        .await
        .unwrap();

    assert_eq!(shared.status(), StatusCode::OK);
    let shared: Value = shared.json().await.unwrap();
    assert_eq!(shared["runId"], read["runId"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_young_reading_that_is_no_evidence_now_is_not_shared() {
    for changed in [
        "UPDATE payout_control SET incarnation = gen_random_uuid()",
        "UPDATE ledger_reconciliation_run SET algorithm_version = 4",
        "UPDATE ledger_reconciliation_run SET ended_at = ended_at + interval '1 hour'",
        "UPDATE ledger_reconciliation_run SET observed_incarnation = NULL, observed_revision = NULL",
    ] {
        let ledger = Ledger::holding(BALANCED_IN_WON).await;
        let instance = ledger.instance("asked").await;
        let young = instance.answered(STRICT).await;
        let shared = instance.answered(SHARED).await;
        ledger.sql(changed).await;

        let after = instance.answered(SHARED).await;

        assert_eq!(shared["runId"], young["runId"]);
        assert_ne!(after["runId"], young["runId"], "{changed}");
        assert_eq!(ledger.runs().await, 2, "{changed}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_reading_that_cannot_be_shared_does_not_bring_back_an_older_one() {
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    let instance = ledger.instance("asked").await;
    let clean = instance.answered(STRICT).await;
    ledger.sql(MERCHANTS_DIFFER_AND_NOTHING_ELSE).await;
    let differs = instance.answered(STRICT).await;

    let shared = instance.answered(SHARED).await;

    assert_eq!(clean["result"], "PASS");
    assert_eq!(shared["result"], "MISMATCH");
    assert!(shared["runId"].as_i64() > differs["runId"].as_i64());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_waited_for_a_pass_is_answered_by_the_newer_reading_that_ended_meanwhile() {
    for newer_result in ["MISMATCH", "PASS"] {
        let ledger = Ledger::holding(BALANCED_IN_WON).await;
        ledger.instance("before").await.answered(STRICT).await;
        ledger.ended(61.0).await;
        let waited_for = ledger.read_by_another_instance_for(4.0).await;
        let waiting = ledger.instance("waits").await.asks(SHARED);
        sleep(Duration::from_millis(500)).await;
        assert_eq!(ledger.runs().await, 2);
        if newer_result == "MISMATCH" {
            ledger.sql(MERCHANTS_DIFFER_AND_NOTHING_ELSE).await;
        }
        let newer = ledger.instance("newer").await.answered(STRICT).await;
        assert_eq!(newer["result"], newer_result);

        ledger.sql(THE_READING_OF_ANOTHER_INSTANCE_PASSES).await;
        let (status, answer) = waiting.await.unwrap();

        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(ledger.outcome(waited_for).await, "COMPLETED");
        assert_eq!(answer["result"], newer_result);
        if newer_result == "PASS" {
            assert_eq!(answer["runId"], newer["runId"]);
            assert_eq!(ledger.runs().await, 3);
        } else {
            assert!(answer["runId"].as_i64() > newer["runId"].as_i64());
            assert_eq!(ledger.runs().await, 4);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_marks_the_readings_past_their_deadline() {
    let ledger = Ledger::holding(BALANCED_IN_WON).await;
    let instance = ledger.instance("asked").await;
    let dead = ledger.read_by_another_instance_for(0.1).await;
    sleep(Duration::from_millis(500)).await;

    let read = instance.answered(SHARED).await;

    assert_eq!(ledger.outcome(dead).await, "ABANDONED");
    assert_eq!(read["runId"], ledger.run_of("asked").await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mismatch_that_a_request_found_shows_in_the_gauges_of_every_instance_without_a_scheduled_reading()
 {
    let ledger = Ledger::holding(EVERY_FIELD_FILLED).await;
    let asked = ledger.instance("asked").await;
    let counting = ledger.instance("counting").await;
    let recounts = tokio::spawn(money_service::recount_reconciliations_every(
        counting.reconciliations.clone(),
        Duration::from_millis(100),
    ));
    asked.answered(SHARED).await;

    let until = Instant::now() + LONG_ENOUGH;
    let found =
        "jaypay_ledger_reconciliation_findings{invariant=\"WALLET_DIFFERS\",currency=\"KRW\"}";
    while !counting.metrics.encode().contains(found) {
        assert!(Instant::now() < until, "{}", counting.metrics.encode());
        sleep(Duration::from_millis(50)).await;
    }
    recounts.abort();

    assert_eq!(ledger.runs().await, 1);
    assert_eq!(
        money_service::RECOUNT_RECONCILIATIONS_EVERY,
        Duration::from_secs(60)
    );
}
