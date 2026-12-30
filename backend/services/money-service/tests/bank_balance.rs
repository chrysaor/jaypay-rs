mod support;

use std::{sync::Arc, time::Duration};

use axum::http::StatusCode;
use jaypay_common::{
    database::{Database, Pool},
    http_client::Url,
    metrics::Metrics,
    workers::Workers,
};
use money_service::{
    BALANCE_TIMING, Balances, Settings,
    adapter::{bank_balance::BalanceTiming, metrics::BankBalanceGauges, web},
    bank_balances,
    domain::{
        SumsRun, SumsState, VerificationTiming, VerifyWhen,
        repair::{Broken, RepairRun, Scope},
    },
    start_bank_balance_workers,
};
use proptest::{
    collection::vec,
    sample::subsequence,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use serde_json::{Value, json};
use support::{
    NOWHERE, Postgres, TEST_TIMEOUT,
    bank_statement::{PretendBanking, reconciled},
    sealed_draft, serve,
};
use tokio::{runtime::Runtime, time::sleep};
use uuid::Uuid;

const STAFF: &str = "operator-kim";
const THE_FENCE: i64 = 60;

struct Books {
    database: Database,
    owner: Database,
    banking: PretendBanking,
    balances: Arc<Balances>,
    settings: Settings,
    metrics: Metrics,
    service: String,
    client: reqwest::Client,
    _postgres: Postgres,
}

impl Books {
    async fn start() -> Self {
        Self::start_on(Postgres::start().await).await
    }

    async fn start_with_a_day_written_before_the_fence(sql: &str) -> Self {
        let books = Self::start_before_the_fence().await;
        books.sql(sql).await;
        books
            ._postgres
            .owner()
            .await
            .migrate(books._postgres.migrations())
            .await
            .unwrap();
        books
    }

    async fn start_before_the_fence() -> Self {
        let postgres = Postgres::start_unmigrated().await;
        let database = postgres.owner().await;
        let mut before = postgres.migrations();
        before.migrations = before
            .migrations
            .iter()
            .filter(|migration| migration.version < THE_FENCE)
            .cloned()
            .collect();
        before.run(postgres.owner().await.pool()).await.unwrap();
        postgres.handed_to_the_owner().await;
        Self::started_on(postgres, database).await
    }

    async fn start_on(postgres: Postgres) -> Self {
        let database = postgres.database().await;
        Self::started_on(postgres, database).await
    }

    async fn started_on(postgres: Postgres, database: Database) -> Self {
        let banking = PretendBanking::default();
        let settings = Settings {
            business_zone: crate::support::business_zone(),
            membership: Url::parse(NOWHERE).unwrap(),
            banking: banking.start().await,
            request_timeout: TEST_TIMEOUT,
            tiers: support::owner_tiers(),
            approval_waits_at_most: support::APPROVAL_WAITS_AT_MOST,
            holds_open: true,
            compares_bank_balances: true,
            failpoints: Arc::default(),
        };
        let metrics = Metrics::default();
        let balances = Arc::new(Self::balances_on(&database, &settings, &metrics));
        let service = format!(
            "http://{}",
            serve(web::bank_balance_routes(balances.clone())).await
        );
        Self {
            database,
            banking,
            balances,
            settings,
            metrics,
            service,
            client: reqwest::Client::new(),
            owner: postgres.owner().await,
            _postgres: postgres,
        }
    }

    fn balances_on(database: &Database, settings: &Settings, metrics: &Metrics) -> Balances {
        Self::balances_timed(database, settings, metrics, BALANCE_TIMING)
    }

    fn balances_reading_for(
        database: &Database,
        settings: &Settings,
        metrics: &Metrics,
        at_most: Duration,
    ) -> Balances {
        Self::balances_timed(
            database,
            settings,
            metrics,
            BalanceTiming {
                reads_the_ledger_for_at_most: at_most,
                ..BALANCE_TIMING
            },
        )
    }

    fn balances_timed(
        database: &Database,
        settings: &Settings,
        metrics: &Metrics,
        timing: BalanceTiming,
    ) -> Balances {
        money_service::bank_balances(
            database.clone(),
            settings,
            BankBalanceGauges::new(metrics),
            metrics.clone(),
            timing,
        )
        .unwrap()
    }

    fn other_instance(&self) -> Balances {
        Self::balances_on(&self.database, &self.settings, &Metrics::default())
    }

    async fn verify(&self) -> SumsRun {
        self.balances.verify_sums(VerifyWhen::Now).await.unwrap()
    }

    async fn verifications(&self) -> Vec<Verification> {
        sqlx::query_as(
            "SELECT comparison_id, summed_until::text AS summed_until, held_summed_by_suspense, state, \
               ARRAY[openings_kept, remittances_kept, payouts_kept, other_kept, recharges_held_kept] AS kept, \
               CASE WHEN openings_counted IS NOT NULL THEN ARRAY[openings_counted, remittances_counted, \
                 payouts_counted, other_counted, recharges_held_counted] END AS counted, \
               entries_counted, lines_counted, failure \
             FROM bank_balance_sum_verification ORDER BY verification_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn kept_sums_become(&self, change: &str) {
        self.sql(&format!(
            "ALTER TABLE bank_balance_comparison DISABLE TRIGGER bank_balance_comparison_is_kept; \
             UPDATE bank_balance_comparison SET {change} WHERE summed_until IS NOT NULL; \
             ALTER TABLE bank_balance_comparison ENABLE TRIGGER bank_balance_comparison_is_kept"
        ))
        .await;
    }

    async fn locked(&self, table: &str) -> sqlx::Transaction<'static, sqlx::Postgres> {
        let mut holder = self.owner.pool().begin().await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE"
        )))
        .execute(&mut *holder)
        .await
        .unwrap();
        holder
    }

    async fn until(&self, what: &str, holds: &str) {
        for _ in 0..4000 {
            let reached: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(holds.to_owned()))
                .fetch_one(self.owner.pool())
                .await
                .unwrap();
            if reached {
                return;
            }
            sleep(Duration::from_millis(5)).await;
        }
        panic!("{what} did not happen");
    }

    async fn until_a_statement_waits_for(&self, table: &str) {
        self.until(
            &format!("a statement waiting for {table}"),
            &format!(
                "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE NOT granted AND relation = '{table}'::regclass)"
            ),
        )
        .await;
    }

    async fn a_mismatch_is_found_while_the_next_day_is_compared(&self, next_day: Value) {
        let mut comparison = self.owner.pool().begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'))")
            .execute(&mut *comparison)
            .await
            .unwrap();
        self.banking.answer("2026-01-10", next_day);
        let balances = self.balances.clone();
        let comparing = tokio::spawn(async move { balances.compare_due_days().await });
        self.until_waiting_for_the_lock_of_the_comparison(1).await;
        let balances = self.balances.clone();
        let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
        self.until_waiting_for_the_lock_of_the_comparison(2).await;
        assert!(self.verifications().await.is_empty());
        comparison.commit().await.unwrap();
        comparing.await.unwrap().unwrap();
        assert_eq!(
            verifying.await.unwrap(),
            Ok(SumsRun::Ended(SumsState::SumMismatch))
        );
        self.compare().await;
    }

    async fn until_waiting_for_the_lock_of_the_comparison(&self, statements: i64) {
        self.until(
            "a statement waiting for the lock of the comparison",
            &format!(
                "SELECT count(*) = {statements} FROM pg_locks WHERE locktype = 'advisory' AND NOT granted"
            ),
        )
        .await;
    }

    async fn until_a_statement_waited_for_the_lock_of_the_comparison_over_the_lock_timeout(&self) {
        self.until_waiting_for_the_lock_of_the_comparison(1).await;
        self.until(
            "a statement that gave up or waited for the lock of the comparison over the lock timeout",
            "SELECT NOT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND NOT granted \
               AND waitstart > clock_timestamp() - interval '1500 milliseconds')",
        )
        .await;
    }

    async fn until_a_statement_waited_for_a_row_and_gave_up(&self) {
        self.until(
            "a statement waiting for a row",
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'transactionid' AND NOT granted)",
        )
        .await;
        self.until(
            "a statement giving up a row it waited for",
            "SELECT NOT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'transactionid' AND NOT granted)",
        )
        .await;
    }

    async fn holding_the_rows_of(&self, table: &str) -> sqlx::Transaction<'static, sqlx::Postgres> {
        let mut holder = self.owner.pool().begin().await.unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT 1 FROM {table} FOR UPDATE"
        )))
        .execute(&mut *holder)
        .await
        .unwrap();
        holder
    }

    async fn holding_the_lock_of_the_comparison(
        &self,
    ) -> sqlx::Transaction<'static, sqlx::Postgres> {
        let mut comparison = self.owner.pool().begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'))")
            .execute(&mut *comparison)
            .await
            .unwrap();
        comparison
    }

    async fn sums_quarantined_on_the_tenth(&self) -> (i64, i64) {
        self.a_ledger_of_every_kind_compared_on_the_tenth().await;
        self.kept_sums_become("other_summed = other_summed + 500")
            .await;
        assert_eq!(self.verify().await, SumsRun::Ended(SumsState::SumMismatch));
        sqlx::query_as("SELECT comparison_id, verification_id FROM bank_balance_sum_verification")
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn comparison_ids(&self) -> Vec<i64> {
        sqlx::query_scalar("SELECT comparison_id FROM bank_balance_comparison ORDER BY day")
            .fetch_all(self.database.pool())
            .await
            .unwrap()
    }

    async fn rows_with_kept_sums(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM bank_balance_comparison WHERE summed_until IS NOT NULL",
        )
        .fetch_one(self.database.pool())
        .await
        .unwrap()
    }

    async fn a_ledger_of_every_kind_compared_on_the_tenth(&self) {
        self.banking
            .answer("", reconciled("2026-01-10", 0, [0, 0, 0], [0, 0]));
        self.entry(
            "opening:5",
            "2026-01-04T10:00:00Z",
            &[("BANK", "", 5000), ("WALLET", "5", -5000)],
        )
        .await;
        self.booked_into_the_bank("top-up-1", "2026-01-06T10:00:00Z", 1000)
            .await;
        self.entry(
            "remittance-1-decrease",
            "2026-01-07T09:00:00Z",
            &[("WALLET", "5", 70), ("BANK", "", -70)],
        )
        .await;
        self.entry(
            "payout:1",
            "2026-01-07T09:30:00Z",
            &[
                ("MERCHANT_PAYABLE", "3", 300),
                ("BANK_TRANSFER_CLEARING", "", -300),
            ],
        )
        .await;
        self.entry(
            "confirmed:payout:1",
            "2026-01-07T10:00:00Z",
            &[("BANK_TRANSFER_CLEARING", "", 300), ("BANK", "", -300)],
        )
        .await;
        self.entry(
            "held:recharge-1",
            "2026-01-08T10:00:00Z",
            &[("BANK", "", 900), ("RECHARGE_SUSPENSE", "recharge-1", -900)],
        )
        .await;
        self.booked_into_the_bank("top-up-2", "2026-01-09T10:00:00Z", 11)
            .await;
        self.compare().await;
    }

    async fn sql(&self, sql: &str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(self.owner.pool())
            .await
            .unwrap();
    }

    async fn sql_without_time_limit(&self, sql: &str) {
        self.sql(&format!(
            "BEGIN; SET LOCAL statement_timeout = 0; {sql}; COMMIT"
        ))
        .await;
    }

    async fn sql_fails(&self, sql: &str) -> String {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(self.owner.pool())
            .await
            .unwrap_err()
            .to_string()
    }

    async fn entry(&self, key: &str, at: &str, lines: &[(&str, &str, i64)]) {
        let mut sql = format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('{key}', '{at}'::timestamptz); "
        );
        for (account, owner, amount) in lines {
            sql.push_str(&format!(
                "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
                 VALUES ('{key}', '{account}', '{owner}', {amount}); "
            ));
        }
        self.sql(&sql).await;
    }

    async fn booked_into_the_bank(&self, key: &str, at: &str, amount: i64) {
        self.entry(key, at, &[("BANK", "", amount), ("WALLET", "7", -amount)])
            .await;
    }

    async fn compare(&self) {
        self.balances.compare_due_days().await.unwrap();
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        let response = self
            .client
            .get(format!("{}{path}", self.service))
            .header("x-jaypay-staff", STAFF)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let response = self
            .client
            .post(format!("{}{path}", self.service))
            .header("x-jaypay-staff", STAFF)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn comparisons(&self) -> Vec<Value> {
        let (status, body) = self.get("/ledger/bank-balance/comparisons").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["comparisons"].as_array().unwrap().clone()
    }

    async fn differences(&self, state: &str) -> Vec<Value> {
        let (status, body) = self
            .get(&format!("/ledger/bank-balance/differences?state={state}"))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["differences"].as_array().unwrap().clone()
    }

    async fn changes(&self, difference_id: &Value) -> Vec<(String, String)> {
        let (status, body) = self
            .get(&format!(
                "/ledger/bank-balance/differences/{difference_id}/changes"
            ))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["changes"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .map(|change| {
                (
                    change["action"].as_str().unwrap().to_owned(),
                    change["changedBy"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    fn gauge(&self, name: &str) -> String {
        self.metrics
            .encode()
            .lines()
            .find(|line| line.starts_with(name) && !line.starts_with('#'))
            .unwrap_or_default()
            .to_owned()
    }
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Verification {
    comparison_id: i64,
    summed_until: String,
    held_summed_by_suspense: bool,
    state: String,
    kept: Vec<i64>,
    counted: Option<Vec<i64>>,
    entries_counted: Option<i64>,
    lines_counted: Option<i64>,
    failure: Option<String>,
}

const SUMS_STATE: &str = "jaypay_bank_balance_sums_state";
const SUMS_NOT_VERIFIED: &str = "jaypay_bank_balance_sums_not_verified_seconds";

fn sums_state(state: &str, value: &str) -> String {
    format!("{SUMS_STATE}{{state=\"{state}\"}} {value}")
}

fn changes(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|(action, by)| ((*action).to_owned(), (*by).to_owned()))
        .collect()
}

#[tokio::test]
async fn the_bank_account_of_the_ledger_at_the_cut_off_agrees_with_the_closing_balance_of_the_statement()
 {
    let books = Books::start().await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 1000, [0, 0, 1000], [0, 0]));
    books
        .booked_into_the_bank("top-up-1", "2026-01-10T14:59:59Z", 1000)
        .await;
    books
        .booked_into_the_bank("top-up-2", "2026-01-10T15:00:00Z", 500)
        .await;

    books.compare().await;
    books.compare().await;

    let compared = books.comparisons().await;
    assert_eq!(compared.len(), 1, "{compared:?}");
    assert_eq!(compared[0]["day"], "2026-01-10");
    assert_eq!(compared[0]["outcome"], "AGREES");
    assert_eq!(compared[0]["ledgerBalance"], 1000);
    assert_eq!(compared[0]["bankBalance"], 1000);
    assert_eq!(compared[0]["unexplained"], 0);
    assert_eq!(compared[0]["cutOff"], "2026-01-10T15:00:00Z");
    assert_eq!(compared[0]["statementRevision"], 2);
    assert!(books.differences("all").await.is_empty());
    assert_eq!(
        books.gauge("jaypay_bank_balance_differences_unresolved"),
        "jaypay_bank_balance_differences_unresolved 0.0"
    );
}

#[tokio::test]
async fn work_in_flight_at_the_cut_off_explains_the_gap_under_its_own_name() {
    let books = Books::start().await;
    books.banking.answer(
        "",
        reconciled("2026-01-10", 600, [0, -300, 1000], [-40, 40]),
    );
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books
        .entry(
            "payout:55",
            "2026-01-10T09:00:00Z",
            &[
                ("MERCHANT_PAYABLES", "9", 300),
                ("BANK_TRANSFER_CLEARING", "payout:55", -300),
            ],
        )
        .await;

    books.compare().await;

    let compared = &books.comparisons().await[0];
    assert_eq!(compared["outcome"], "EXPLAINED", "{compared}");
    assert_eq!(compared["payoutsInFlight"], 300);
    assert_eq!(compared["statementDifferences"], -40);
    assert_eq!(compared["bookedAfterTheCutOff"], 40);
    assert_eq!(compared["unexplained"], 0);
}

#[tokio::test]
async fn a_batch_that_moved_counts_as_a_payout_before_its_payments_are_confirmed() {
    for (moved_at, outcome, in_flight, ledger) in [
        ("2026-01-10T10:00:00Z", "AGREES", 0, 700),
        ("2026-01-10T15:00:00Z", "EXPLAINED", 300, 1000),
    ] {
        let books = Books::start().await;
        let batch = "0198a000-0000-7000-8000-000000000001";
        books
            .banking
            .answer("", reconciled("2026-01-10", 700, [0, -300, 1000], [0, 0]));
        books
            .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
            .await;
        books
            .entry(
                "payout:55",
                "2026-01-10T09:00:00Z",
                &[
                    ("MERCHANT_PAYABLES", "9", 300),
                    ("BANK_TRANSFER_CLEARING", "payout:55", -300),
                ],
            )
            .await;
        books
            .entry(
                &format!("confirmed:payout-batch:{batch}"),
                moved_at,
                &[
                    (
                        "BANK_TRANSFER_CLEARING",
                        &format!("payout-batch:{batch}"),
                        300,
                    ),
                    ("BANK", "", -300),
                ],
            )
            .await;

        books.compare().await;

        let compared = &books.comparisons().await[0];
        assert_eq!(compared["outcome"], outcome, "{moved_at}: {compared}");
        assert_eq!(compared["payoutsInFlight"], in_flight, "{moved_at}");
        assert_eq!(compared["ledgerBalance"], ledger, "{moved_at}");
        assert_eq!(compared["unexplained"], 0, "{moved_at}");
    }
}

const BATCH: &str = "0198a000-0000-7000-8000-000000000001";

impl Books {
    async fn batch_of_a_payout(&self, moved_at: &str) {
        self.booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
            .await;
        self.entry(
            "payout:55",
            "2026-01-10T09:00:00Z",
            &[
                ("MERCHANT_PAYABLES", "9", 300),
                ("BANK_TRANSFER_CLEARING", "payout:55", -300),
            ],
        )
        .await;
        self.sql(&format!(
            "INSERT INTO payout_obligation (payment_id, debit_request_id, entry_key, merchant_id, owed, \
               offset_kept, sent, provenance, control_incarnation, control_revision) \
               SELECT 55, 'payment-55-decrease', 'payout:55', 9, 300, 0, 300, 'LIVE', incarnation, revision \
               FROM payout_control; \
             INSERT INTO payout_batch_input (payment_id, merchant_id, batch_order) VALUES (55, 9, 1); \
             {}; \
             INSERT INTO payout_batch (batch_id, merchant_id, currency, payout_day, amount, payments) \
               VALUES ('{BATCH}', 9, 'KRW', '2026-01-10', 300, 1); \
             INSERT INTO payout_batch_item (batch_id, payment_id, sent) VALUES ('{BATCH}', 55, 300)",
            sealed_draft(BATCH, 9, "2026-01-10", 300, 1)
        ))
        .await;
        let clearing = format!("payout-batch:{BATCH}");
        self.entry(
            &format!("confirmed:payout-batch:{BATCH}"),
            moved_at,
            &[
                ("BANK_TRANSFER_CLEARING", &clearing, 300),
                ("BANK", "", -300),
            ],
        )
        .await;
    }

    async fn the_batch_came_back(&self, at: &str) {
        let clearing = format!("payout-batch:{BATCH}");
        self.entry(
            &format!("returned:payout-batch:{BATCH}"),
            at,
            &[
                ("BANK", "", 300),
                ("BANK_TRANSFER_CLEARING", &clearing, -300),
            ],
        )
        .await;
    }

    async fn first_comparison(&self, bank: Value) -> [Value; 3] {
        self.banking.answer("", bank);
        self.compare().await;
        let compared = &self.comparisons().await[0];
        ["outcome", "payoutsInFlight", "unexplained"].map(|named| compared[named].clone())
    }
}

#[tokio::test]
async fn a_payout_that_left_with_its_batch_hides_no_other_money_that_is_missing() {
    let books = Books::start().await;
    books.batch_of_a_payout("2026-01-10T10:00:00Z").await;

    let compared = books
        .first_comparison(reconciled("2026-01-10", 500, [0, -500, 1000], [0, 0]))
        .await;

    assert_eq!(compared, [json!("DIFFERENCE_FOUND"), json!(0), json!(200)]);
}

#[tokio::test]
async fn a_payout_whose_batch_moved_after_the_cut_off_was_in_flight_at_the_cut_off() {
    let books = Books::start().await;
    books.batch_of_a_payout("2026-01-10T15:00:00Z").await;
    books
        .entry(
            "confirmed:payout:55",
            "2026-01-10T15:01:00Z",
            &[
                ("BANK_TRANSFER_CLEARING", "payout:55", 300),
                (
                    "BANK_TRANSFER_CLEARING",
                    &format!("payout-batch:{BATCH}"),
                    -300,
                ),
            ],
        )
        .await;

    let compared = books
        .first_comparison(reconciled("2026-01-10", 700, [0, -300, 1000], [0, 0]))
        .await;

    assert_eq!(compared, [json!("EXPLAINED"), json!(300), json!(0)]);
}

#[tokio::test]
async fn a_batch_that_came_back_is_no_payout_and_nothing_else_in_the_sums() {
    let books = Books::start().await;
    books.batch_of_a_payout("2026-01-10T10:00:00Z").await;
    books.the_batch_came_back("2026-01-10T11:00:00Z").await;

    let compared = books
        .first_comparison(reconciled("2026-01-10", 1000, [0, 0, 1000], [0, 0]))
        .await;

    assert_eq!(compared, [json!("AGREES"), json!(0), json!(0)]);
}

#[tokio::test]
async fn an_unexplained_difference_stays_open_until_a_person_resolves_it_with_evidence() {
    let books = Books::start().await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 900, [0, 0, 900], [0, 0]));
    books
        .booked_into_the_bank("top-up-1", "2026-01-10T10:00:00Z", 1000)
        .await;

    books.compare().await;

    let compared = &books.comparisons().await[0];
    assert_eq!(compared["outcome"], "DIFFERENCE_FOUND");
    assert_eq!(compared["unexplained"], 100);
    let open = books.differences("unresolved").await;
    assert_eq!(open.len(), 1);
    assert_eq!(open[0]["amount"], 100);
    assert_eq!(open[0]["state"], "OPEN");
    assert_eq!(
        books.gauge("jaypay_bank_balance_differences_unresolved"),
        "jaypay_bank_balance_differences_unresolved 1.0"
    );
    let id = open[0]["differenceId"].clone();
    let reason = json!({ "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank charged a fee we did not book" });

    let investigated = books
        .post(
            &format!("/ledger/bank-balance/differences/{id}/investigate"),
            reason.clone(),
        )
        .await;
    let again = books
        .post(
            &format!("/ledger/bank-balance/differences/{id}/investigate"),
            reason.clone(),
        )
        .await;
    let without_evidence = books
        .post(
            &format!("/ledger/bank-balance/differences/{id}/resolve"),
            reason.clone(),
        )
        .await;
    let mut with_evidence = reason.clone();
    with_evidence["reference"] = json!("fee-advice-2026-01-10");
    let resolved = books
        .post(
            &format!("/ledger/bank-balance/differences/{id}/resolve"),
            with_evidence,
        )
        .await;
    let missing = books
        .post(
            "/ledger/bank-balance/differences/999999/investigate",
            reason,
        )
        .await;

    assert_eq!(investigated.0, StatusCode::OK, "{}", investigated.1);
    assert_eq!(investigated.1["state"], "INVESTIGATING");
    assert_eq!(again.0, StatusCode::CONFLICT);
    assert_eq!(again.1["error"], "DIFFERENCE_STATE_CONFLICT");
    assert_eq!(without_evidence.0, StatusCode::BAD_REQUEST);
    assert_eq!(without_evidence.1["error"], "EVIDENCE_REQUIRED");
    assert_eq!(resolved.0, StatusCode::OK, "{}", resolved.1);
    assert_eq!(resolved.1["state"], "RESOLVED");
    assert_eq!(resolved.1["resolution"], "RESOLVED_BY_STAFF");
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
    assert_eq!(missing.1["error"], "DIFFERENCE_NOT_FOUND");
    assert_eq!(
        books.changes(&id).await,
        changes(&[
            ("FOUND", "SYSTEM"),
            ("INVESTIGATE", "STAFF"),
            ("RESOLVE", "STAFF")
        ])
    );
    assert!(books.differences("unresolved").await.is_empty());
    assert_eq!(
        books.gauge("jaypay_bank_balance_differences_unresolved"),
        "jaypay_bank_balance_differences_unresolved 0.0"
    );
}

#[tokio::test]
async fn a_later_day_that_agrees_closes_the_open_differences_before_it() {
    let books = Books::start().await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 900, [0, 0, 900], [0, 0]));
    books
        .booked_into_the_bank("top-up-1", "2026-01-10T10:00:00Z", 1000)
        .await;
    books.compare().await;
    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::Verified));
    books.banking.answer(
        "2026-01-10",
        reconciled("2026-01-11", 1000, [0, 0, 1000], [0, 0]),
    );

    books.compare().await;

    let outcomes: Vec<Value> = books
        .comparisons()
        .await
        .iter()
        .map(|compared| json!([compared["day"], compared["outcome"]]))
        .collect();
    assert_eq!(
        outcomes,
        [
            json!(["2026-01-11", "AGREES"]),
            json!(["2026-01-10", "DIFFERENCE_FOUND"])
        ]
    );
    let all = books.differences("all").await;
    assert_eq!(all.len(), 1);
    assert_eq!(all[0]["state"], "RESOLVED");
    assert_eq!(all[0]["resolution"], "CLOSED_BY_A_LATER_DAY");
    assert_eq!(all[0]["closedByDay"], "2026-01-11");
    assert_eq!(
        books.changes(&all[0]["differenceId"]).await,
        changes(&[("FOUND", "SYSTEM"), ("CLOSED_BY_A_LATER_DAY", "SYSTEM")])
    );
}

#[tokio::test]
async fn a_day_not_reconciled_or_not_answered_is_tried_again_under_its_name() {
    let books = Books::start().await;
    books.banking.silent(true);
    books.compare().await;
    assert!(books.comparisons().await.is_empty());
    books.banking.silent(false);
    books.banking.answer(
        "",
        json!({ "state": "NOT_RECONCILED", "day": "2026-01-10", "outcome": "STATEMENT_NOT_ISSUED" }),
    );

    books.compare().await;
    books.compare().await;
    let not_reconciled = books.comparisons().await;
    books.banking.silent(true);
    books.compare().await;
    let not_answered = books.comparisons().await;
    books.banking.silent(false);
    books
        .banking
        .answer("", reconciled("2026-01-10", 0, [0, 0, 0], [0, 0]));
    books.compare().await;
    let compared = books.comparisons().await;

    assert_eq!(not_reconciled.len(), 1);
    assert_eq!(not_reconciled[0]["outcome"], "STATEMENT_NOT_RECONCILED");
    assert_eq!(not_reconciled[0]["attempts"], 2);
    assert_eq!(not_reconciled[0]["comparedAt"], Value::Null);
    assert_eq!(not_answered[0]["outcome"], "BANKING_DID_NOT_ANSWER");
    assert_eq!(not_answered[0]["attempts"], 3);
    assert_eq!(compared.len(), 1);
    assert_eq!(compared[0]["outcome"], "AGREES");
    assert_eq!(compared[0]["attempts"], 4);
    assert_ne!(compared[0]["comparedAt"], Value::Null);
    assert_eq!(
        books.gauge("jaypay_bank_balance_days_not_compared"),
        "jaypay_bank_balance_days_not_compared 0.0"
    );
}

#[tokio::test]
async fn what_a_comparison_found_and_every_change_of_a_difference_are_kept_as_written() {
    let books = Books::start().await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 900, [0, 0, 900], [0, 0]));
    books
        .booked_into_the_bank("top-up-1", "2026-01-10T10:00:00Z", 1000)
        .await;
    books.compare().await;

    for (sql, refused) in [
        (
            "UPDATE bank_balance_difference_change SET reason = 'other'",
            "kept as it was written",
        ),
        (
            "DELETE FROM bank_balance_difference_change",
            "kept as it was written",
        ),
        ("DELETE FROM bank_balance_difference", "never deleted"),
        (
            "UPDATE bank_balance_difference SET amount = 1",
            "does not change",
        ),
        (
            "UPDATE bank_balance_comparison SET unexplained = 0",
            "does not change",
        ),
        ("DELETE FROM bank_balance_comparison", "never deleted"),
    ] {
        let failure = books.sql_fails(sql).await;
        assert!(failure.contains(refused), "{sql}: {failure}");
    }
    let failure = books
        .sql_fails(
            "INSERT INTO bank_balance_difference_change (difference_id, action, state_before, state_after, \
               changed_by, staff, reason_code, reason) \
             SELECT difference_id, 'RESOLVE', 'OPEN', 'RESOLVED', 'STAFF', 'kim', 'OTHER', 'no evidence' \
             FROM bank_balance_difference",
        )
        .await;
    assert!(failure.contains("resolves_with_evidence"), "{failure}");
}

#[tokio::test]
async fn two_instances_comparing_at_once_compare_a_day_once() {
    let books = Books::start().await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 900, [0, 0, 900], [0, 0]));
    books
        .booked_into_the_bank("top-up-1", "2026-01-10T10:00:00Z", 1000)
        .await;
    let other = Books::balances_on(&books.database, &books.settings, &books.metrics);

    let (first, second) = tokio::join!(books.balances.compare_due_days(), other.compare_due_days());

    let mut compared = 0;
    for run in [first, second] {
        compared += match run {
            Ok(days) => days.len(),
            Err(_) => other.compare_due_days().await.unwrap().len(),
        };
    }
    assert_eq!(compared, 1);
    assert_eq!(books.comparisons().await.len(), 1);
    let all = books.differences("all").await;
    assert_eq!(all.len(), 1);
    assert_eq!(
        books.changes(&all[0]["differenceId"]).await,
        changes(&[("FOUND", "SYSTEM")])
    );
}

#[tokio::test]
async fn a_comparison_adds_what_came_since_the_sum_of_the_one_before_and_does_not_read_that_again()
{
    let books = Books::start().await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 1500, [0, 0, 1500], [0, 0]));
    books
        .booked_into_the_bank("top-up-old", "2026-01-05T10:00:00Z", 1000)
        .await;
    books
        .entry(
            "recharge-9-held",
            "2026-01-06T10:00:00Z",
            &[("BANK", "", 300), ("RECHARGE_SUSPENSE", "recharge-9", -300)],
        )
        .await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-10T10:00:00Z", 500)
        .await;

    books.compare().await;
    books
        .sql("DELETE FROM ledger_line WHERE entry_key = 'top-up-old'")
        .await;
    books.banking.answer(
        "2026-01-10",
        reconciled("2026-01-11", 1700, [0, 0, 1700], [0, 0]),
    );
    books
        .entry(
            "recharge-9-released",
            "2026-01-11T09:00:00Z",
            &[("RECHARGE_SUSPENSE", "recharge-9", 300), ("BANK", "", -300)],
        )
        .await;
    books
        .booked_into_the_bank("top-up-2", "2026-01-11T10:00:00Z", 200)
        .await;
    books.compare().await;

    let compared = books.comparisons().await;
    assert_eq!(compared[1]["outcome"], "EXPLAINED", "{compared:?}");
    assert_eq!(compared[1]["ledgerBalance"], 1800);
    assert_eq!(compared[1]["topUpsInFlight"], 300);
    assert_eq!(compared[0]["outcome"], "AGREES", "{compared:?}");
    assert_eq!(compared[0]["ledgerBalance"], 1700);
    assert_eq!(compared[0]["topUpsInFlight"], 0);
    let summed: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT summed_until::text, other_summed, recharges_held_summed \
         FROM bank_balance_comparison ORDER BY day",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        summed,
        [
            ("2026-01-08 15:00:00+00".to_owned(), 1300, 300),
            ("2026-01-09 15:00:00+00".to_owned(), 1300, 300)
        ]
    );
}

#[tokio::test]
async fn a_comparison_counts_as_held_what_moved_into_the_suspense_of_a_top_up_whatever_its_key() {
    let books = Books::start().await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 700, [0, 0, 700], [0, 0]));
    books
        .booked_into_the_bank("order-1-held", "2026-01-05T10:00:00Z", 500)
        .await;
    books
        .entry(
            "adjustment:0f8b",
            "2026-01-05T11:00:00Z",
            &[("BANK", "", 200), ("RECHARGE_SUSPENSE", "recharge-1", -200)],
        )
        .await;
    books
        .entry(
            "held:recharge-3",
            "2026-01-06T10:00:00Z",
            &[("BANK", "", 300), ("RECHARGE_SUSPENSE", "recharge-3", -300)],
        )
        .await;

    books.compare().await;

    let compared = books.comparisons().await;
    assert_eq!(compared[0]["outcome"], "EXPLAINED", "{compared:?}");
    assert_eq!(compared[0]["ledgerBalance"], 1000);
    let held: Vec<i64> = sqlx::query_scalar(
        "SELECT recharges_held_summed FROM bank_balance_comparison WHERE summed_until IS NOT NULL",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(held, [300]);
}

#[tokio::test]
async fn a_comparison_counts_again_the_sums_a_day_before_the_fence_counted_as_held_by_the_end_of_a_key()
 {
    let books = Books::start_with_a_day_written_before_the_fence(
        "INSERT INTO bank_balance_comparison (day, outcome, attempts, cut_off, statement_revision, \
           ledger_balance, bank_balance, unexplained, compared_at, summed_until, openings_summed, \
           remittances_summed, payouts_summed, other_summed, recharges_held_summed) \
         VALUES ('2026-01-08', 'EXPLAINED', 1, '2026-01-08 15:00:00+00', 1, 500, 0, 0, now(), \
           '2026-01-07 15:00:00+00', 0, 0, 0, 0, 500)",
    )
    .await;
    books.banking.answer(
        "2026-01-08",
        reconciled("2026-01-10", 500, [0, 0, 500], [0, 0]),
    );
    books
        .booked_into_the_bank("order-1-held", "2026-01-05T10:00:00Z", 500)
        .await;

    books.compare().await;

    let summed: Vec<(String, i64, i64, bool)> = sqlx::query_as(
        "SELECT day::text, other_summed, recharges_held_summed, held_summed_by_suspense \
         FROM bank_balance_comparison ORDER BY day",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        summed,
        [
            ("2026-01-08".to_owned(), 0, 500, false),
            ("2026-01-10".to_owned(), 500, 0, true)
        ]
    );
}

#[tokio::test]
async fn a_comparison_that_does_not_read_the_ledger_in_time_is_kept_as_not_compared_and_tried_again()
 {
    let books = Books::start().await;
    books.banking.answer(
        "",
        reconciled("2026-01-10", 100_000, [0, 0, 100_000], [0, 0]),
    );
    books
        .sql_without_time_limit(
            "INSERT INTO ledger_entry (entry_key, recorded_at) \
             SELECT 'top-up-' || n, '2026-01-10T10:00:00Z'::timestamptz FROM generate_series(1, 100000) n; \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             SELECT 'top-up-' || n, 'BANK', '', 1 FROM generate_series(1, 100000) n; \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             SELECT 'top-up-' || n, 'WALLET', '7', -1 FROM generate_series(1, 100000) n",
        )
        .await;
    let hurried = Books::balances_reading_for(
        &books.database,
        &books.settings,
        &books.metrics,
        Duration::from_millis(1),
    );

    let in_a_hurry = hurried.compare_due_days().await;

    assert!(in_a_hurry.is_err());
    let compared = books.comparisons().await;
    assert_eq!(compared.len(), 1, "{compared:?}");
    assert_eq!(compared[0]["day"], "2026-01-10");
    assert_eq!(compared[0]["outcome"], "LEDGER_NOT_READ");
    assert_eq!(compared[0]["attempts"], 1);
    assert_eq!(
        books.gauge("jaypay_bank_balance_days_not_compared"),
        "jaypay_bank_balance_days_not_compared 1.0"
    );

    books.compare().await;

    let compared = books.comparisons().await;
    assert_eq!(compared.len(), 1, "{compared:?}");
    assert_eq!(compared[0]["outcome"], "AGREES");
    assert_eq!(compared[0]["attempts"], 2);
    assert_eq!(
        books.gauge("jaypay_bank_balance_days_not_compared"),
        "jaypay_bank_balance_days_not_compared 0.0"
    );
}

#[tokio::test]
async fn an_entry_committed_after_a_comparison_with_a_time_before_its_cut_off_is_in_the_sums_of_the_next()
 {
    let books = Books::start().await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 1000, [0, 0, 1000], [0, 0]));
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    let mut written_late = books.owner.pool().begin().await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO ledger_entry (entry_key, recorded_at) \
           VALUES ('top-up-late', '2026-01-09T09:00:00Z'::timestamptz); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
           VALUES ('top-up-late', 'BANK', '', 400), ('top-up-late', 'WALLET', '7', -400)",
    )
    .execute(&mut *written_late)
    .await
    .unwrap();

    books.compare().await;
    written_late.commit().await.unwrap();
    books.banking.answer(
        "2026-01-10",
        reconciled("2026-01-11", 1600, [0, 0, 1600], [0, 0]),
    );
    books
        .booked_into_the_bank("top-up-2", "2026-01-11T10:00:00Z", 200)
        .await;
    books.compare().await;

    let compared = books.comparisons().await;
    assert_eq!(compared[1]["ledgerBalance"], 1000, "{compared:?}");
    assert_eq!(compared[0]["outcome"], "AGREES", "{compared:?}");
    assert_eq!(compared[0]["ledgerBalance"], 1600);
    let summed: Vec<(String, i64)> = sqlx::query_as(
        "SELECT summed_until::text, other_summed FROM bank_balance_comparison ORDER BY day",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        summed,
        [
            ("2026-01-08 15:00:00+00".to_owned(), 0),
            ("2026-01-09 15:00:00+00".to_owned(), 1400)
        ]
    );
}

#[tokio::test]
async fn the_sums_a_comparison_keeps_and_what_it_adds_are_what_the_whole_ledger_holds_at_its_cut_off()
 {
    let books = Books::start().await;
    books
        .entry(
            "opening:5",
            "2026-01-04T10:00:00Z",
            &[("BANK", "", 5000), ("WALLET", "5", -5000)],
        )
        .await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-06T10:00:00Z", 1000)
        .await;
    let days = [
        ("", "2026-01-10"),
        ("2026-01-10", "2026-01-11"),
        ("2026-01-11", "2026-01-12"),
        ("2026-01-12", "2026-01-13"),
    ];
    for (number, (after, day)) in days.into_iter().enumerate() {
        books
            .banking
            .answer(after, reconciled(day, 0, [0, 0, 0], [0, 0]));
        books
            .entry(
                &format!("remittance-{number}-decrease"),
                &format!("{day}T09:00:00Z"),
                &[("WALLET", "5", 70), ("BANK", "", -70)],
            )
            .await;
        books
            .entry(
                &format!("confirmed:payout:{number}"),
                &format!("{day}T10:00:00Z"),
                &[("BANK_TRANSFER_CLEARING", "", 300), ("BANK", "", -300)],
            )
            .await;
        books
            .entry(
                &format!("held:recharge-{number}"),
                &format!("{day}T11:00:00Z"),
                &[
                    ("BANK", "", 900),
                    ("RECHARGE_SUSPENSE", &format!("recharge-{number}"), -900),
                ],
            )
            .await;
        books
            .booked_into_the_bank(
                &format!("top-up-after-the-cut-off-{number}"),
                &format!("{day}T15:00:00Z"),
                11,
            )
            .await;
        books.compare().await;
    }

    let kept: Vec<(String, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT compared.day::text, compared.ledger_balance, \
           (SELECT coalesce(sum(line.amount), 0)::bigint FROM ledger_line line \
              JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
              WHERE line.account_type = 'BANK' AND entry.recorded_at < compared.cut_off), \
           compared.openings_summed + compared.remittances_summed + compared.payouts_summed \
             + compared.other_summed, \
           (SELECT coalesce(sum(line.amount), 0)::bigint FROM ledger_line line \
              JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
              WHERE line.account_type = 'BANK' AND entry.recorded_at < compared.summed_until) \
         FROM bank_balance_comparison compared ORDER BY compared.day",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        kept,
        [
            ("2026-01-10".to_owned(), 6530, 6530, 6000, 6000),
            ("2026-01-11".to_owned(), 7071, 7071, 6000, 6000),
            ("2026-01-12".to_owned(), 7612, 7612, 6530, 6530),
            ("2026-01-13".to_owned(), 8153, 8153, 7071, 7071)
        ]
    );
}

#[tokio::test]
async fn the_sums_a_comparison_keeps_are_verified_when_the_whole_ledger_summed_again_gives_them() {
    let books = Books::start().await;
    assert_eq!(books.verify().await, SumsRun::NothingKept);
    assert!(books.verifications().await.is_empty());
    assert_eq!(
        books.gauge(SUMS_NOT_VERIFIED),
        format!("{SUMS_NOT_VERIFIED} 0.0")
    );
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    assert_eq!(
        books.gauge(&sums_state("UNVERIFIED", "")),
        sums_state("UNVERIFIED", "1.0")
    );
    let comparison_id: i64 =
        sqlx::query_scalar("SELECT comparison_id FROM bank_balance_comparison")
            .fetch_one(books.database.pool())
            .await
            .unwrap();

    let run = books.verify().await;

    assert_eq!(run, SumsRun::Ended(SumsState::Verified));
    assert_eq!(
        books.verifications().await,
        [Verification {
            comparison_id,
            summed_until: "2026-01-08 15:00:00+00".to_owned(),
            held_summed_by_suspense: true,
            state: "VERIFIED".to_owned(),
            kept: vec![5000, -70, -300, 1900, 900],
            counted: Some(vec![5000, -70, -300, 1900, 900]),
            entries_counted: Some(5),
            lines_counted: Some(5),
            failure: None,
        }]
    );
    assert_eq!(
        books.gauge(&sums_state("VERIFIED", "")),
        sums_state("VERIFIED", "1.0")
    );
    assert_eq!(
        books.gauge(&sums_state("UNVERIFIED", "")),
        sums_state("UNVERIFIED", "0.0")
    );
    assert_eq!(
        books.balances.verify_sums(VerifyWhen::WhenDue).await,
        Ok(SumsRun::NotDue)
    );
    assert_eq!(books.verifications().await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_verification_is_kept_when_the_clock_of_the_database_stepped_back_since_it_started() {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    books
        .sql(
            "CREATE SEQUENCE public.steps_of_the_clock; \
             CREATE FUNCTION public.clock_timestamp() RETURNS timestamptz LANGUAGE sql AS \
               'SELECT pg_catalog.clock_timestamp() - make_interval(secs => 5 * nextval(''public.steps_of_the_clock''))'; \
             GRANT USAGE ON SEQUENCE public.steps_of_the_clock TO money_service; \
             ALTER DATABASE money SET search_path = public, pg_catalog",
        )
        .await;
    let stepping_back = books._postgres.database().await;
    let balances = Books::balances_on(&stepping_back, &books.settings, &Metrics::default());

    let run = balances.verify_sums(VerifyWhen::Now).await;

    assert_eq!(run, Ok(SumsRun::Ended(SumsState::Verified)));
    let kept: (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE ended_at = started_at) \
         FROM bank_balance_sum_verification",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert_eq!(kept, (1, 1));
}

async fn a_wrong_kept_sum_is_a_mismatch(change: &str, kept: [i64; 5]) {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    let compared = books.comparisons().await;
    let differences = books.differences("all").await;
    books.kept_sums_become(change).await;

    let run = books.verify().await;

    assert_eq!(run, SumsRun::Ended(SumsState::SumMismatch));
    let verified = books.verifications().await;
    assert_eq!(verified.len(), 1, "{verified:?}");
    assert_eq!(verified[0].state, "SUM_MISMATCH");
    assert_eq!(verified[0].kept, kept);
    assert_eq!(verified[0].counted, Some(vec![5000, -70, -300, 1900, 900]));
    assert_eq!(verified[0].failure, None);
    assert_eq!(books.comparisons().await, compared);
    assert_eq!(books.differences("all").await, differences);
    assert_eq!(
        books.gauge(&sums_state("SUM_MISMATCH", "")),
        sums_state("SUM_MISMATCH", "1.0")
    );
    assert_eq!(
        books.gauge(&sums_state("VERIFIED", "")),
        sums_state("VERIFIED", "0.0")
    );
}

#[tokio::test]
async fn two_kept_sums_that_are_wrong_by_amounts_that_cancel_are_a_sum_mismatch_and_no_difference_with_the_bank()
 {
    a_wrong_kept_sum_is_a_mismatch(
        "other_summed = other_summed + 500, remittances_summed = remittances_summed - 500",
        [5000, -570, -300, 2400, 900],
    )
    .await;
}

#[tokio::test]
async fn a_kept_sum_of_the_top_ups_held_that_is_wrong_is_a_sum_mismatch_though_the_balance_of_the_bank_is_the_same()
 {
    a_wrong_kept_sum_is_a_mismatch(
        "recharges_held_summed = recharges_held_summed - 1",
        [5000, -70, -300, 1900, 899],
    )
    .await;
}

#[tokio::test]
async fn an_entry_committed_behind_the_kept_sums_is_a_sum_mismatch() {
    let books = Books::start().await;
    let mut written_late = books.owner.pool().begin().await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO ledger_entry (entry_key, recorded_at) \
           VALUES ('top-up-late', '2026-01-05T09:00:00Z'::timestamptz); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
           VALUES ('top-up-late', 'BANK', '', 400), ('top-up-late', 'WALLET', '7', -400)",
    )
    .execute(&mut *written_late)
    .await
    .unwrap();
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::Verified));

    written_late.commit().await.unwrap();
    let run = books.verify().await;

    assert_eq!(run, SumsRun::Ended(SumsState::SumMismatch));
    let verified = books.verifications().await;
    assert_eq!(verified[1].kept, [5000, -70, -300, 1900, 900]);
    assert_eq!(verified[1].counted, Some(vec![5000, -70, -300, 2300, 900]));
    assert_eq!(verified[1].entries_counted, Some(6));
    assert_eq!(verified[1].lines_counted, Some(6));
}

#[tokio::test]
async fn a_verification_that_does_not_end_in_time_is_a_failure_and_the_verified_one_before_it_stays()
 {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::Verified));
    let before = books.verifications().await;
    let hurried = Books::balances_timed(
        &books.database,
        &books.settings,
        &books.metrics,
        BalanceTiming {
            verifies_the_sums_for_at_most: Duration::from_millis(300),
            ..BALANCE_TIMING
        },
    );
    let ledger = books.locked("ledger_line").await;

    let in_a_hurry = hurried.verify_sums(VerifyWhen::Now).await;

    assert_eq!(
        in_a_hurry,
        Ok(SumsRun::Ended(SumsState::VerificationFailed))
    );
    let verified = books.verifications().await;
    assert_eq!(verified.len(), 2, "{verified:?}");
    assert_eq!(verified[0], before[0]);
    assert_eq!(verified[0].state, "VERIFIED");
    assert_eq!(verified[1].state, "VERIFICATION_FAILED");
    assert_eq!(verified[1].comparison_id, before[0].comparison_id);
    assert_eq!(verified[1].kept, before[0].kept);
    assert_eq!(verified[1].counted, None);
    assert_eq!(verified[1].entries_counted, None);
    assert!(
        verified[1]
            .failure
            .as_deref()
            .is_some_and(|failure| failure.contains("statement timeout")),
        "{verified:?}"
    );
    assert_eq!(
        books.balances.verify_sums(VerifyWhen::WhenDue).await,
        Ok(SumsRun::NotDue)
    );
    assert_eq!(
        books.gauge(&sums_state("VERIFICATION_FAILED", "")),
        sums_state("VERIFICATION_FAILED", "1.0")
    );

    ledger.rollback().await.unwrap();
    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::Verified));
    assert_eq!(books.verifications().await.len(), 3);
    assert_eq!(
        books.gauge(&sums_state("VERIFIED", "")),
        sums_state("VERIFIED", "1.0")
    );
}

#[tokio::test]
async fn a_failure_after_a_sum_mismatch_leaves_the_sums_a_mismatch() {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    books
        .kept_sums_become("other_summed = other_summed + 1")
        .await;
    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::SumMismatch));
    let hurried = Books::balances_timed(
        &books.database,
        &books.settings,
        &books.metrics,
        BalanceTiming {
            verifies_the_sums_for_at_most: Duration::from_millis(300),
            ..BALANCE_TIMING
        },
    );
    let ledger = books.locked("ledger_line").await;

    let in_a_hurry = hurried.verify_sums(VerifyWhen::Now).await;

    ledger.rollback().await.unwrap();
    assert_eq!(
        in_a_hurry,
        Ok(SumsRun::Ended(SumsState::VerificationFailed))
    );
    assert_eq!(
        books.balances.verify_sums(VerifyWhen::WhenDue).await,
        Ok(SumsRun::NotDue)
    );
    assert_eq!(
        books.gauge(&sums_state("SUM_MISMATCH", "")),
        sums_state("SUM_MISMATCH", "1.0")
    );
    assert_eq!(
        books.gauge(&sums_state("VERIFICATION_FAILED", "")),
        sums_state("VERIFICATION_FAILED", "0.0")
    );
}

#[tokio::test]
async fn sums_a_comparison_adds_to_mismatched_ones_stay_a_mismatch_until_newer_sums_are_verified() {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    books
        .kept_sums_become("other_summed = other_summed + 1")
        .await;
    books
        .booked_into_the_bank("top-up-3", "2026-01-09T11:00:00Z", 40)
        .await;
    books
        .a_mismatch_is_found_while_the_next_day_is_compared(reconciled(
            "2026-01-11",
            0,
            [0, 0, 0],
            [0, 0],
        ))
        .await;

    let kept: Vec<i64> = sqlx::query_scalar(
        "SELECT comparison_id FROM bank_balance_comparison WHERE summed_until IS NOT NULL ORDER BY day",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(kept.len(), 2);
    let verified = books.verifications().await;
    assert_eq!(verified.len(), 1, "{verified:?}");
    assert_eq!(verified[0].comparison_id, kept[0]);
    assert_eq!(
        books.gauge(&sums_state("SUM_MISMATCH", "")),
        sums_state("SUM_MISMATCH", "1.0")
    );
    assert_eq!(
        books.gauge(&sums_state("UNVERIFIED", "")),
        sums_state("UNVERIFIED", "0.0")
    );

    let hurried = Books::balances_timed(
        &books.database,
        &books.settings,
        &books.metrics,
        BalanceTiming {
            verifies_the_sums_for_at_most: Duration::from_millis(300),
            ..BALANCE_TIMING
        },
    );
    let ledger = books.locked("ledger_line").await;
    let in_a_hurry = hurried.verify_sums(VerifyWhen::Now).await;
    ledger.rollback().await.unwrap();

    assert_eq!(
        in_a_hurry,
        Ok(SumsRun::Ended(SumsState::VerificationFailed))
    );
    assert_eq!(
        books.balances.verify_sums(VerifyWhen::WhenDue).await,
        Ok(SumsRun::NotDue)
    );
    let verified = books.verifications().await;
    assert_eq!(verified.len(), 2, "{verified:?}");
    assert_eq!(verified[1].comparison_id, kept[1]);
    assert_eq!(verified[1].state, "VERIFICATION_FAILED");
    assert_eq!(
        books.gauge(&sums_state("SUM_MISMATCH", "")),
        sums_state("SUM_MISMATCH", "1.0")
    );
    assert_eq!(
        books.gauge(&sums_state("VERIFICATION_FAILED", "")),
        sums_state("VERIFICATION_FAILED", "0.0")
    );

    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::SumMismatch));
    assert_eq!(
        books.gauge(&sums_state("SUM_MISMATCH", "")),
        sums_state("SUM_MISMATCH", "1.0")
    );

    books
        .kept_sums_become("other_summed = other_summed - 1")
        .await;
    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::Verified));
    assert_eq!(books.verifications().await[3].comparison_id, kept[1]);
    assert_eq!(
        books.gauge(&sums_state("VERIFIED", "")),
        sums_state("VERIFIED", "1.0")
    );
    assert_eq!(
        books.gauge(&sums_state("SUM_MISMATCH", "")),
        sums_state("SUM_MISMATCH", "0.0")
    );
}

#[tokio::test]
async fn a_verification_that_ended_is_its_result_though_the_gauges_were_not_counted_after_it() {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    books
        .sql("ALTER TABLE bank_balance_difference RENAME TO bank_balance_difference_away")
        .await;

    let run = books.balances.verify_sums(VerifyWhen::Now).await;

    assert_eq!(run, Ok(SumsRun::Ended(SumsState::Verified)));
    assert_eq!(VerifyWhen::Now.after(&run), VerifyWhen::WhenDue);
    assert_eq!(
        books.balances.verify_sums(VerifyWhen::WhenDue).await,
        Ok(SumsRun::NotDue)
    );
    assert_eq!(books.verifications().await.len(), 1);
}

#[tokio::test]
async fn two_instances_verifying_at_once_verify_the_sums_once() {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    let other = books.other_instance();

    let (first, second) = tokio::join!(
        books.balances.verify_sums(VerifyWhen::WhenDue),
        other.verify_sums(VerifyWhen::WhenDue)
    );

    let mut runs = [first.unwrap(), second.unwrap()];
    runs.sort_by_key(|run| matches!(run, SumsRun::Ended(_)));
    assert!(
        matches!(runs[0], SumsRun::NotDue | SumsRun::AnotherRuns),
        "{runs:?}"
    );
    assert_eq!(runs[1], SumsRun::Ended(SumsState::Verified));
    assert_eq!(books.verifications().await.len(), 1);
}

#[tokio::test]
async fn an_instance_does_not_verify_while_another_one_does() {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    let other = books.other_instance();
    let ledger = books.locked("ledger_line").await;
    let balances = books.balances.clone();
    let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
    books.until_a_statement_waits_for("ledger_line").await;

    let meanwhile = other.verify_sums(VerifyWhen::Now).await;

    ledger.rollback().await.unwrap();
    assert_eq!(meanwhile, Ok(SumsRun::AnotherRuns));
    assert_eq!(
        verifying.await.unwrap(),
        Ok(SumsRun::Ended(SumsState::Verified))
    );
    assert_eq!(books.verifications().await.len(), 1);
}

#[tokio::test]
async fn a_verification_sums_up_to_the_sums_it_began_with_when_a_comparison_keeps_new_ones_meanwhile()
 {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    books
        .booked_into_the_bank("top-up-3", "2026-01-09T11:00:00Z", 40)
        .await;
    let ledger = books.locked("ledger_line").await;
    let balances = books.balances.clone();
    let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::WhenDue).await });
    books.until_a_statement_waits_for("ledger_line").await;

    books
        .banking
        .answer("2026-01-10", reconciled("2026-01-11", 0, [0, 0, 0], [0, 0]));
    let balances = books.balances.clone();
    let comparing = tokio::spawn(async move { balances.compare_due_days().await });
    books
        .until(
            "the comparison of the next day waiting for the ledger under its lock",
            "SELECT count(*) = 2 FROM pg_locks WHERE NOT granted AND relation = 'ledger_line'::regclass",
        )
        .await;
    assert!(books.verifications().await.is_empty());
    ledger.rollback().await.unwrap();

    assert_eq!(
        verifying.await.unwrap(),
        Ok(SumsRun::Ended(SumsState::Verified))
    );
    comparing.await.unwrap().unwrap();
    books.compare().await;
    let kept: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT comparison_id, summed_until::text, other_summed FROM bank_balance_comparison ORDER BY day",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(kept[0].1, "2026-01-08 15:00:00+00");
    assert_eq!(kept[1].1, "2026-01-09 15:00:00+00");
    assert_eq!((kept[0].2, kept[1].2), (1900, 1951));
    let verified = books.verifications().await;
    assert_eq!(verified.len(), 1, "{verified:?}");
    assert_eq!(verified[0].comparison_id, kept[0].0);
    assert_eq!(verified[0].summed_until, kept[0].1);
    assert_eq!(verified[0].kept, [5000, -70, -300, 1900, 900]);
    assert_eq!(verified[0].counted, Some(vec![5000, -70, -300, 1900, 900]));
    assert_eq!(
        books.gauge(&sums_state("UNVERIFIED", "")),
        sums_state("UNVERIFIED", "1.0")
    );
}

#[tokio::test]
async fn the_worker_verifies_the_sums_when_it_starts_and_again_when_they_are_due() {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::Verified));
    let due_at_once = Arc::new(Books::balances_timed(
        &books.database,
        &books.settings,
        &books.metrics,
        BalanceTiming {
            verifies_the_sums: VerificationTiming {
                every: Duration::ZERO,
                ..BALANCE_TIMING.verifies_the_sums
            },
            ..BALANCE_TIMING
        },
    ));

    let at_the_start = tokio::spawn(money_service::verify_bank_balance_sums_every(
        books.balances.clone(),
        Duration::from_millis(10),
    ));
    books
        .until(
            "the verification at the start",
            "SELECT count(*) = 2 FROM bank_balance_sum_verification",
        )
        .await;
    at_the_start.abort();
    let when_due = tokio::spawn(money_service::verify_bank_balance_sums_every(
        due_at_once,
        Duration::from_millis(10),
    ));
    books
        .until(
            "the verifications that are due",
            "SELECT count(*) >= 5 FROM bank_balance_sum_verification",
        )
        .await;
    when_due.abort();

    let verified = books.verifications().await;
    assert!(verified.iter().all(|run| run.state == "VERIFIED"));
}

fn the_ledger_as_the_wrong_sums_have_it(day: &str) -> Value {
    reconciled(day, 7041, [-70, -300, 2411], [0, 0])
}

fn the_ledger_as_it_is(day: &str) -> Value {
    reconciled(day, 6541, [-70, -300, 1911], [0, 0])
}

fn built_on(compared: &Value) -> Value {
    json!([
        compared["builtOnComparisonId"],
        compared["builtOnSumsState"],
        compared["builtOnVerificationId"]
    ])
}

#[tokio::test]
async fn a_day_on_mismatched_sums_is_compared_with_the_whole_ledger_though_the_bank_agrees_with_the_wrong_sums()
 {
    let books = Books::start().await;
    let (tenth, mismatch) = books.sums_quarantined_on_the_tenth().await;
    books.banking.answer(
        "2026-01-10",
        the_ledger_as_the_wrong_sums_have_it("2026-01-11"),
    );

    books.compare().await;

    let compared = books.comparisons().await;
    assert_eq!(compared[0]["day"], "2026-01-11");
    assert_eq!(compared[0]["outcome"], "DIFFERENCE_FOUND");
    assert_eq!(compared[0]["ledgerBalance"], 6541);
    assert_eq!(compared[0]["bankBalance"], 7041);
    assert_eq!(compared[0]["unexplained"], -500);
    assert_eq!(
        built_on(&compared[0]),
        json!([tenth, "SUM_MISMATCH", mismatch])
    );
    assert_eq!(built_on(&compared[1]), json!([null, null, null]));
    let open = books.differences("unresolved").await;
    assert_eq!(open.len(), 2, "{open:?}");
    assert_eq!(open[0]["day"], "2026-01-11");
    assert_eq!(open[0]["amount"], -500);
    assert_eq!(books.rows_with_kept_sums().await, 1);
    assert_eq!(
        books.gauge(&sums_state("SUM_MISMATCH", "")),
        sums_state("SUM_MISMATCH", "1.0")
    );
}

#[tokio::test]
async fn days_on_mismatched_sums_keep_no_sums_and_close_no_difference_until_the_sums_are_verified_again()
 {
    let books = Books::start().await;
    let (tenth, mismatch) = books.sums_quarantined_on_the_tenth().await;
    books
        .banking
        .answer("2026-01-10", the_ledger_as_it_is("2026-01-11"));
    books
        .banking
        .answer("2026-01-11", the_ledger_as_it_is("2026-01-12"));

    books.compare().await;

    let compared = books.comparisons().await;
    assert_eq!(compared.len(), 3, "{compared:?}");
    for day in &compared[..2] {
        assert_eq!(day["outcome"], "AGREES", "{day}");
        assert_eq!(day["ledgerBalance"], 6541);
        assert_eq!(built_on(day), json!([tenth, "SUM_MISMATCH", mismatch]));
    }
    assert_eq!(books.rows_with_kept_sums().await, 1);
    let open = books.differences("unresolved").await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0]["day"], "2026-01-10");

    books
        .kept_sums_become("other_summed = other_summed - 500")
        .await;
    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::Verified));
    let verified: i64 =
        sqlx::query_scalar("SELECT max(verification_id) FROM bank_balance_sum_verification")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    books
        .booked_into_the_bank("top-up-3", "2026-01-12T10:00:00Z", 40)
        .await;
    books.banking.answer(
        "2026-01-12",
        reconciled("2026-01-13", 6581, [-70, -300, 1951], [0, 0]),
    );

    books.compare().await;

    let compared = books.comparisons().await;
    assert_eq!(compared[0]["day"], "2026-01-13");
    assert_eq!(compared[0]["outcome"], "AGREES");
    assert_eq!(built_on(&compared[0]), json!([tenth, "VERIFIED", verified]));
    assert_eq!(books.rows_with_kept_sums().await, 2);
    assert!(books.differences("unresolved").await.is_empty());
    let all = books.differences("all").await;
    assert_eq!(all[0]["closedByDay"], "2026-01-13");
    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::Verified));
    let verified = books.verifications().await;
    assert_eq!(
        verified.last().unwrap().kept,
        [5000, -70, -300, 1911, 900],
        "{verified:?}"
    );
}

#[tokio::test]
async fn a_day_on_mismatched_sums_whose_whole_ledger_is_not_summed_in_time_is_not_compared_and_no_difference()
 {
    let books = Books::start().await;
    let (tenth, mismatch) = books.sums_quarantined_on_the_tenth().await;
    books.banking.answer(
        "2026-01-10",
        the_ledger_as_the_wrong_sums_have_it("2026-01-11"),
    );
    let hurried = Books::balances_reading_for(
        &books.database,
        &books.settings,
        &books.metrics,
        Duration::from_millis(300),
    );
    let ledger = books.locked("ledger_line").await;

    let in_a_hurry = hurried.compare_due_days().await;

    ledger.rollback().await.unwrap();
    assert!(in_a_hurry.is_err());
    let compared = books.comparisons().await;
    assert_eq!(compared.len(), 2, "{compared:?}");
    assert_eq!(compared[0]["day"], "2026-01-11");
    assert_eq!(compared[0]["outcome"], "LEDGER_NOT_READ");
    assert_eq!(compared[0]["comparedAt"], Value::Null);
    assert_eq!(compared[0]["unexplained"], Value::Null);
    assert_eq!(
        built_on(&compared[0]),
        json!([tenth, "SUM_MISMATCH", mismatch])
    );
    let all = books.differences("all").await;
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0]["day"], "2026-01-10");

    let mut comparison = books.owner.pool().begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'))")
        .execute(&mut *comparison)
        .await
        .unwrap();
    let before_the_state_is_read = hurried.compare_due_days().await;
    comparison.rollback().await.unwrap();

    assert!(before_the_state_is_read.is_err());
    let compared = books.comparisons().await;
    assert_eq!(compared[0]["outcome"], "LEDGER_NOT_READ");
    assert_eq!(compared[0]["attempts"], 1);
    assert_eq!(
        built_on(&compared[0]),
        json!([tenth, "SUM_MISMATCH", mismatch])
    );

    books.compare().await;

    let compared = books.comparisons().await;
    assert_eq!(compared[0]["outcome"], "DIFFERENCE_FOUND");
    assert_eq!(compared[0]["attempts"], 2);
    assert_eq!(compared[0]["unexplained"], -500);
    assert_eq!(books.rows_with_kept_sums().await, 1);
}

#[tokio::test]
async fn a_day_on_sums_not_verified_agrees_and_closes_a_difference_only_once_sums_are_verified() {
    let books = Books::start().await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 900, [0, 0, 900], [0, 0]));
    books.banking.answer(
        "2026-01-10",
        reconciled("2026-01-11", 1000, [0, 0, 1000], [0, 0]),
    );
    books
        .booked_into_the_bank("top-up-1", "2026-01-10T10:00:00Z", 1000)
        .await;
    let hurried = Books::balances_timed(
        &books.database,
        &books.settings,
        &books.metrics,
        BalanceTiming {
            verifies_the_sums_for_at_most: Duration::from_millis(300),
            ..BALANCE_TIMING
        },
    );

    books.compare().await;

    let compared = books.comparisons().await;
    let days = books.comparison_ids().await;
    assert_eq!(compared[0]["day"], "2026-01-11");
    assert_eq!(compared[0]["outcome"], "AGREES");
    assert_eq!(built_on(&compared[0]), json!([days[0], "UNVERIFIED", null]));
    assert_eq!(compared[1]["outcome"], "DIFFERENCE_FOUND");
    assert_eq!(books.differences("unresolved").await.len(), 1);

    let ledger = books.locked("ledger_line").await;
    assert_eq!(
        hurried.verify_sums(VerifyWhen::Now).await,
        Ok(SumsRun::Ended(SumsState::VerificationFailed))
    );
    ledger.rollback().await.unwrap();
    let failed: i64 =
        sqlx::query_scalar("SELECT max(verification_id) FROM bank_balance_sum_verification")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    books.banking.answer(
        "2026-01-11",
        reconciled("2026-01-12", 1000, [0, 0, 1000], [0, 0]),
    );
    books.compare().await;

    let compared = books.comparisons().await;
    assert_eq!(compared[0]["day"], "2026-01-12");
    assert_eq!(compared[0]["outcome"], "AGREES");
    assert_eq!(
        built_on(&compared[0]),
        json!([days[1], "VERIFICATION_FAILED", failed])
    );
    assert_eq!(books.differences("unresolved").await.len(), 1);

    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::Verified));
    let verified: i64 =
        sqlx::query_scalar("SELECT max(verification_id) FROM bank_balance_sum_verification")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    books.banking.answer(
        "2026-01-12",
        reconciled("2026-01-13", 1000, [0, 0, 1000], [0, 0]),
    );

    books.compare().await;

    let compared = books.comparisons().await;
    let days = books.comparison_ids().await;
    assert_eq!(compared[0]["day"], "2026-01-13");
    assert_eq!(compared[0]["outcome"], "AGREES");
    assert_eq!(
        built_on(&compared[0]),
        json!([days[2], "VERIFIED", verified])
    );
    assert!(books.differences("unresolved").await.is_empty());
    let all = books.differences("all").await;
    assert_eq!(all.len(), 1);
    assert_eq!(all[0]["resolution"], "CLOSED_BY_A_LATER_DAY");
    assert_eq!(all[0]["closedByDay"], "2026-01-13");
    assert_eq!(
        books.changes(&all[0]["differenceId"]).await,
        changes(&[("FOUND", "SYSTEM"), ("CLOSED_BY_A_LATER_DAY", "SYSTEM")])
    );
}

#[tokio::test]
async fn a_verification_that_waits_too_long_for_a_comparison_writes_nothing_and_is_no_failure() {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::Verified));
    let hurried = Arc::new(Books::balances_timed(
        &books.database,
        &books.settings,
        &books.metrics,
        BalanceTiming {
            verifies_the_sums_for_at_most: Duration::from_millis(300),
            a_verification_waits_for_a_comparison_for_at_most: Duration::from_millis(600),
            ..BALANCE_TIMING
        },
    ));
    let mut comparison = books.owner.pool().begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'))")
        .execute(&mut *comparison)
        .await
        .unwrap();

    let waiting = hurried.clone();
    let verifying = tokio::spawn(async move { waiting.verify_sums(VerifyWhen::Now).await });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    let waited_too_long = verifying.await.unwrap();

    assert_eq!(waited_too_long, Ok(SumsRun::ComparisonRuns));
    assert_eq!(VerifyWhen::Now.after(&waited_too_long), VerifyWhen::Now);
    let verified = books.verifications().await;
    assert_eq!(verified.len(), 1, "{verified:?}");
    assert_eq!(verified[0].state, "VERIFIED");

    comparison.rollback().await.unwrap();
    assert_eq!(
        hurried.verify_sums(VerifyWhen::Now).await,
        Ok(SumsRun::Ended(SumsState::Verified))
    );
    let verified = books.verifications().await;
    assert_eq!(verified.len(), 2, "{verified:?}");
    assert_eq!(verified[1].state, "VERIFIED");
}

#[tokio::test]
async fn a_verification_waits_for_a_comparison_longer_than_the_lock_timeout_of_the_pool() {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    let comparison = books.holding_the_lock_of_the_comparison().await;

    let balances = books.balances.clone();
    let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
    books
        .until_a_statement_waited_for_the_lock_of_the_comparison_over_the_lock_timeout()
        .await;
    assert!(books.verifications().await.is_empty());
    comparison.rollback().await.unwrap();

    assert_eq!(
        verifying.await.unwrap(),
        Ok(SumsRun::Ended(SumsState::Verified))
    );
    assert_eq!(books.verifications().await.len(), 1);
}

#[tokio::test]
async fn a_comparison_waits_for_another_one_longer_than_the_lock_timeout_of_the_pool() {
    let books = Books::start().await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 1000, [0, 0, 1000], [0, 0]));
    books
        .booked_into_the_bank("top-up-1", "2026-01-10T10:00:00Z", 1000)
        .await;
    let comparison = books.holding_the_lock_of_the_comparison().await;

    let balances = books.balances.clone();
    let comparing = tokio::spawn(async move { balances.compare_due_days().await });
    books
        .until_a_statement_waited_for_the_lock_of_the_comparison_over_the_lock_timeout()
        .await;
    comparison.rollback().await.unwrap();

    assert_eq!(comparing.await.unwrap().map(|days| days.len()), Ok(1));
    let compared = books.comparisons().await;
    assert_eq!(compared.len(), 1, "{compared:?}");
    assert_eq!(compared[0]["outcome"], "AGREES");
    assert_eq!(compared[0]["attempts"], 1);
}

#[tokio::test]
async fn a_comparison_that_holds_its_lock_gives_up_a_row_after_the_lock_timeout_of_the_pool() {
    let books = Books::start().await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 900, [0, 0, 900], [0, 0]));
    books
        .booked_into_the_bank("top-up-1", "2026-01-10T10:00:00Z", 1000)
        .await;
    books.compare().await;
    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::Verified));
    books.banking.answer(
        "2026-01-10",
        reconciled("2026-01-11", 1000, [0, 0, 1000], [0, 0]),
    );
    let holder = books.holding_the_rows_of("bank_balance_difference").await;

    let balances = books.balances.clone();
    let comparing = tokio::spawn(async move { balances.compare_due_days().await });
    books.until_a_statement_waited_for_a_row_and_gave_up().await;
    comparing.await.unwrap().ok();
    let compared = books.comparisons().await;
    assert_eq!(compared[0]["day"], "2026-01-11");
    assert_eq!(compared[0]["outcome"], "LEDGER_NOT_READ");
    holder.rollback().await.unwrap();

    books.compare().await;
    let compared = books.comparisons().await;
    assert_eq!(compared[0]["outcome"], "AGREES");
    assert_eq!(books.differences("all").await[0]["state"], "RESOLVED");
}

#[tokio::test]
async fn a_verification_that_holds_the_lock_of_the_comparison_gives_up_a_row_after_the_lock_timeout_of_the_pool()
 {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    let holder = books.holding_the_rows_of("bank_balance_comparison").await;

    let balances = books.balances.clone();
    let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
    books.until_a_statement_waited_for_a_row_and_gave_up().await;
    assert!(verifying.await.unwrap().is_err());
    assert!(books.verifications().await.is_empty());
    holder.rollback().await.unwrap();

    assert_eq!(books.verify().await, SumsRun::Ended(SumsState::Verified));
}

#[tokio::test]
async fn two_instances_comparing_at_once_on_mismatched_sums_compare_the_day_once_with_the_whole_ledger()
 {
    let books = Books::start().await;
    let (tenth, mismatch) = books.sums_quarantined_on_the_tenth().await;
    books.banking.answer(
        "2026-01-10",
        the_ledger_as_the_wrong_sums_have_it("2026-01-11"),
    );
    let other = books.other_instance();

    let (first, second) = tokio::join!(books.balances.compare_due_days(), other.compare_due_days());

    let mut compared = 0;
    for run in [first, second] {
        compared += match run {
            Ok(days) => days.len(),
            Err(_) => other.compare_due_days().await.unwrap().len(),
        };
    }
    assert_eq!(compared, 1);
    let compared = books.comparisons().await;
    assert_eq!(compared.len(), 2, "{compared:?}");
    assert_eq!(compared[0]["outcome"], "DIFFERENCE_FOUND");
    assert_eq!(compared[0]["attempts"], 1);
    assert_eq!(compared[0]["unexplained"], -500);
    assert_eq!(
        built_on(&compared[0]),
        json!([tenth, "SUM_MISMATCH", mismatch])
    );
    let all = books.differences("all").await;
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(
        books.changes(&all[0]["differenceId"]).await,
        changes(&[("FOUND", "SYSTEM")])
    );
    assert_eq!(books.rows_with_kept_sums().await, 1);
}

#[tokio::test]
async fn a_mismatch_found_while_a_day_is_compared_is_written_after_that_day_and_holds_for_the_sums_it_kept()
 {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    books
        .kept_sums_become("other_summed = other_summed + 500")
        .await;
    books
        .a_mismatch_is_found_while_the_next_day_is_compared(the_ledger_as_the_wrong_sums_have_it(
            "2026-01-11",
        ))
        .await;
    let (tenth, mismatch): (i64, i64) =
        sqlx::query_as("SELECT comparison_id, verification_id FROM bank_balance_sum_verification")
            .fetch_one(books.database.pool())
            .await
            .unwrap();

    let compared = books.comparisons().await;
    assert_eq!(compared[0]["day"], "2026-01-11");
    assert_eq!(compared[0]["outcome"], "AGREES");
    assert_eq!(built_on(&compared[0]), json!([tenth, "UNVERIFIED", null]));
    assert_eq!(books.rows_with_kept_sums().await, 2);
    assert_eq!(books.differences("unresolved").await.len(), 1);

    books.banking.answer(
        "2026-01-11",
        the_ledger_as_the_wrong_sums_have_it("2026-01-12"),
    );
    books.compare().await;

    let compared = books.comparisons().await;
    assert_eq!(compared[0]["day"], "2026-01-12");
    assert_eq!(compared[0]["outcome"], "DIFFERENCE_FOUND");
    assert_eq!(compared[0]["unexplained"], -500);
    assert_eq!(
        built_on(&compared[0]),
        json!([compared[1]["comparisonId"], "SUM_MISMATCH", mismatch])
    );
    assert_eq!(books.rows_with_kept_sums().await, 2);
}

const BANK: &str = "BANK";
const FIRST_HOUR: u32 = 3 * 24;
const LAST_HOUR: u32 = 14 * 24;
const KINDS: u8 = 14;
const CASES: u32 = 24;

#[derive(Clone, Debug)]
struct Drawn {
    key: String,
    recorded: u32,
    committed: u32,
    lines: Vec<(&'static str, String, i64)>,
}

impl Drawn {
    fn new(number: usize, (kind, recorded, late, amount): (u8, u32, u32, i64)) -> Self {
        let nobody = String::new;
        let top_up = format!("recharge-{number}");
        let (key, lines) = match kind {
            0 => (
                format!("opening:{number}"),
                vec![
                    (BANK, nobody(), amount),
                    ("WALLET", "5".to_owned(), -amount),
                ],
            ),
            1 => (
                format!("remittance-{number}-decrease"),
                vec![
                    ("WALLET", "5".to_owned(), amount),
                    (BANK, nobody(), -amount),
                ],
            ),
            2 => (
                format!("remittance-{number}-refund"),
                vec![
                    (BANK, nobody(), amount),
                    ("WALLET", "5".to_owned(), -amount),
                ],
            ),
            3 => (
                format!("confirmed:remittance-{number}-decrease"),
                vec![
                    ("BANK_TRANSFER_CLEARING", nobody(), amount),
                    (BANK, nobody(), -amount),
                ],
            ),
            4 => (
                format!("confirmed:payout:{number}"),
                vec![
                    ("BANK_TRANSFER_CLEARING", nobody(), amount),
                    (BANK, nobody(), -amount),
                ],
            ),
            5 => (
                format!("top-up-{number}"),
                vec![
                    (BANK, nobody(), amount),
                    ("WALLET", "7".to_owned(), -amount),
                ],
            ),
            6 => (
                format!("held:{top_up}"),
                vec![
                    (BANK, nobody(), amount),
                    ("RECHARGE_SUSPENSE", top_up, -amount),
                ],
            ),
            7 => (
                format!("released:{top_up}"),
                vec![
                    ("RECHARGE_SUSPENSE", top_up, amount),
                    (BANK, nobody(), -amount),
                ],
            ),
            8 => (
                format!("adjustment:{number}"),
                vec![
                    (BANK, nobody(), amount),
                    ("RECHARGE_SUSPENSE", top_up, -amount),
                ],
            ),
            9 => (
                format!("confirmed:payout-batch:{number}"),
                vec![
                    ("BANK_TRANSFER_CLEARING", nobody(), amount),
                    (BANK, nobody(), -amount),
                ],
            ),
            10 => (
                format!("returned:payout-batch:{number}"),
                vec![
                    (BANK, nobody(), amount),
                    ("BANK_TRANSFER_CLEARING", nobody(), -amount),
                ],
            ),
            11 => (
                format!("returned:payout:{number}"),
                vec![
                    (BANK, nobody(), amount),
                    ("BANK_TRANSFER_CLEARING", nobody(), -amount),
                ],
            ),
            12 => (
                format!("payout:{number}"),
                vec![
                    ("MERCHANT_PAYABLE", "3".to_owned(), amount),
                    ("BANK_TRANSFER_CLEARING", nobody(), -amount),
                ],
            ),
            _ => (
                format!("order-{number}-held"),
                vec![
                    (BANK, nobody(), amount),
                    (BANK, nobody(), 1),
                    ("RECHARGE_SUSPENSE", top_up, -amount - 1),
                ],
            ),
        };
        Self {
            key,
            recorded,
            committed: recorded + late,
            lines,
        }
    }

    fn recorded_at(&self) -> String {
        format!(
            "2026-01-{:02}T{:02}:00:00Z",
            self.recorded / 24 + 1,
            self.recorded % 24
        )
    }

    fn in_the_bank(&self) -> Vec<i64> {
        self.lines
            .iter()
            .filter(|(account, _, _)| *account == BANK)
            .map(|(_, _, amount)| *amount)
            .collect()
    }

    fn sums(&self) -> [i64; 5] {
        let bank: i64 = self.in_the_bank().iter().sum();
        let of = |prefixes: &[&str]| prefixes.iter().any(|prefix| self.key.starts_with(prefix));
        let moves_the_suspense = self
            .lines
            .iter()
            .any(|(account, _, _)| *account == "RECHARGE_SUSPENSE");
        let held = moves_the_suspense && !of(&["adjustment:"]);
        let opening = of(&["opening:"]);
        let remittance = of(&["remittance-", "confirmed:remittance-"]);
        let payout = of(&[
            "confirmed:payout:",
            "confirmed:payout-batch:",
            "returned:payout-batch:",
        ]);
        let amount_if = |named: bool| if named { bank } else { 0 };
        [
            amount_if(opening),
            amount_if(remittance),
            amount_if(payout),
            amount_if(!opening && !remittance && !payout),
            amount_if(held),
        ]
    }
}

fn cut_off_hour(day: u32) -> u32 {
    (day - 1) * 24 + 15
}

impl Books {
    async fn forget_everything(&self) {
        self.banking.forget();
        self.sql(
            "TRUNCATE bank_balance_sum_verification, bank_balance_difference_change, \
               bank_balance_difference, bank_balance_comparison, bank_balance_checkpoint, \
               bank_balance_checkpoint_state, ledger_line, ledger_entry CASCADE; \
             INSERT INTO bank_balance_checkpoint_state (algorithm_version, eligibility, head_standing, lines_unseen, revision) \
               VALUES (1, 'UNVERIFIED', 'UNVERIFIED', 0, 0)",
        )
        .await;
    }

    async fn kept_sums_are_what_the_ledger_holds(
        &self,
        entries: &[Drawn],
        days: &[u32],
    ) -> Result<(), String> {
        self.forget_everything().await;
        let mut committed = vec![false; entries.len()];
        let mut day_before = String::new();
        for day in days {
            for (number, entry) in entries.iter().enumerate() {
                if !committed[number] && entry.committed <= cut_off_hour(*day) {
                    let lines: Vec<(&str, &str, i64)> = entry
                        .lines
                        .iter()
                        .map(|(account, owner, amount)| (*account, owner.as_str(), *amount))
                        .collect();
                    self.entry(&entry.key, &entry.recorded_at(), &lines).await;
                    committed[number] = true;
                }
            }
            let day_named = format!("2026-01-{day:02}");
            self.banking
                .answer(&day_before, reconciled(&day_named, 0, [0, 0, 0], [0, 0]));
            self.compare().await;
            day_before = day_named;

            let run = self.verify().await;

            let summed: Vec<&Drawn> = entries
                .iter()
                .filter(|entry| entry.recorded + 48 < cut_off_hour(*day))
                .collect();
            let mut expected = [0; 5];
            for entry in &summed {
                for (sum, amount) in expected.iter_mut().zip(entry.sums()) {
                    *sum += amount;
                }
            }
            let in_the_bank: Vec<Vec<i64>> = summed
                .iter()
                .map(|entry| entry.in_the_bank())
                .filter(|lines| !lines.is_empty())
                .collect();
            let last = self.verifications().await.pop();
            let expected = Some(Verification {
                comparison_id: last.as_ref().map_or(0, |last| last.comparison_id),
                summed_until: format!("2026-01-{:02} 15:00:00+00", day - 2),
                held_summed_by_suspense: true,
                state: "VERIFIED".to_owned(),
                kept: expected.to_vec(),
                counted: Some(expected.to_vec()),
                entries_counted: Some(in_the_bank.len() as i64),
                lines_counted: Some(in_the_bank.iter().map(Vec::len).sum::<usize>() as i64),
                failure: None,
            });
            if run != SumsRun::Ended(SumsState::Verified) || last != expected {
                return Err(format!(
                    "after the comparison of day {day}: {run:?}, recorded {last:?}, expected {expected:?}"
                ));
            }
            let observed = self.observations().await.pop();
            if observed
                .as_ref()
                .is_none_or(|seen| seen.evidence != "BOTH_MATCH")
            {
                return Err(format!("the checkpoint of day {day} has {observed:?}"));
            }
        }
        Ok(())
    }
}

#[test]
fn any_entries_committed_in_any_order_give_the_same_kept_sums_recount_and_checkpoint() {
    let mut config = Config {
        failure_persistence: None,
        ..Config::default()
    };
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = CASES;
    }
    if config.rng_seed == RngSeed::Random {
        config.rng_seed = RngSeed::Fixed(Uuid::new_v4().as_u64_pair().0);
    }
    let again = format!(
        "PROPTEST_RNG_SEED={} PROPTEST_CASES={} cargo test -p money-service --test bank_balance any_entries",
        config.rng_seed, config.cases
    );
    let runtime = Runtime::new().unwrap();
    let books = runtime.block_on(Books::start());
    let drawn = (
        vec(
            (0..KINDS, FIRST_HOUR..LAST_HOUR, 0u32..48, 1i64..10_000),
            1..40,
        ),
        subsequence((8u32..=14).collect::<Vec<_>>(), 1..=7),
    );

    let outcome = TestRunner::new(config).run(&drawn, |(entries, days)| {
        let entries: Vec<Drawn> = entries
            .into_iter()
            .enumerate()
            .map(|(number, entry)| Drawn::new(number, entry))
            .collect();
        runtime
            .block_on(books.kept_sums_are_what_the_ledger_holds(&entries, &days))
            .map_err(TestCaseError::fail)
    });

    runtime.block_on(async move { drop(books) });
    if let Err(failure) = outcome {
        panic!("{failure}\nRun it again with: {again}");
    }
}

#[derive(Debug, sqlx::FromRow)]
struct Observation {
    day: String,
    chain: Option<String>,
    evidence: String,
    failure: Option<String>,
    checkpoint_id: Option<i64>,
    tail: Option<Vec<i64>>,
    new_total: Option<Vec<i64>>,
    reference: Option<Vec<i64>>,
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Checkpoint {
    checkpoint_id: i64,
    origin: String,
    root_checkpoint_id: Option<i64>,
    built_on_checkpoint_id: Option<i64>,
    generation_id: i64,
    summed: Vec<i64>,
    closed_since: Option<Vec<i64>>,
    dated_since: Option<Vec<i64>>,
}

impl Books {
    async fn observations(&self) -> Vec<Observation> {
        sqlx::query_as(
            "SELECT day::text, chain, evidence, failure, checkpoint_id, tail, new_total, reference \
             FROM bank_balance_observation ORDER BY observation_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn checkpoints(&self) -> Vec<Checkpoint> {
        sqlx::query_as(
            "SELECT checkpoint_id, origin, root_checkpoint_id, built_on_checkpoint_id, generation_id, \
               summed, closed_since, dated_since \
             FROM bank_balance_checkpoint ORDER BY checkpoint_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn eligibility(&self) -> String {
        sqlx::query_scalar("SELECT eligibility FROM bank_balance_checkpoint_state")
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn compared_on(&self, after: &str, day: &str, closing: i64) {
        self.banking
            .answer(after, reconciled(day, closing, [0, 0, closing], [0, 0]));
        self.compare().await;
    }

    fn gauge_line(&self, line: &str) -> bool {
        self.metrics.encode().lines().any(|encoded| encoded == line)
    }
}

fn days_and_evidence(observations: &[Observation]) -> Vec<(&str, Option<&str>, &str)> {
    observations
        .iter()
        .map(|seen| {
            (
                seen.day.as_str(),
                seen.chain.as_deref(),
                seen.evidence.as_str(),
            )
        })
        .collect()
}

#[tokio::test]
async fn each_comparison_moves_the_checkpoint_on_and_the_checkpoint_with_its_tail_is_the_whole_ledger_of_the_same_snapshot()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books
        .entry(
            "recharge-9-held",
            "2026-01-10T10:00:00Z",
            &[("BANK", "", 300), ("RECHARGE_SUSPENSE", "recharge-9", -300)],
        )
        .await;
    books.compared_on("", "2026-01-10", 1300).await;
    books
        .booked_into_the_bank("top-up-2", "2026-01-11T10:00:00Z", 200)
        .await;
    books.compared_on("2026-01-10", "2026-01-11", 1500).await;

    let observations = books.observations().await;
    assert_eq!(
        days_and_evidence(&observations),
        [
            ("2026-01-10", Some("ROOT"), "BOTH_MATCH"),
            ("2026-01-11", Some("INCREMENT"), "BOTH_MATCH")
        ]
    );
    assert_eq!(
        observations[1].reference.as_deref(),
        Some(&[0, 0, 0, 1500, 300, 3, 3][..])
    );
    assert_eq!(observations[1].new_total, observations[1].reference);
    let checkpoints = books.checkpoints().await;
    assert_eq!(checkpoints.len(), 2, "{checkpoints:?}");
    assert_eq!(checkpoints[0].origin, "REBUILT");
    assert_eq!(checkpoints[0].root_checkpoint_id, None);
    assert_eq!(checkpoints[1].origin, "INCREMENT");
    assert_eq!(
        checkpoints[1].built_on_checkpoint_id,
        Some(checkpoints[0].checkpoint_id)
    );
    assert_eq!(
        checkpoints[1].root_checkpoint_id,
        Some(checkpoints[0].checkpoint_id)
    );
    assert_eq!(
        observations[1].checkpoint_id,
        Some(checkpoints[1].checkpoint_id)
    );
    assert_eq!(books.eligibility().await, "UNVERIFIED");
    let generation: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT system_identifier, timeline FROM bank_balance_generation")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    assert!(
        generation.0.is_some() && generation.1.is_some(),
        "{generation:?}"
    );
    assert!(
        books.gauge_line(
            "jaypay_bank_balance_checkpoint_eligibility{eligibility=\"UNVERIFIED\"} 1.0"
        )
    );
    assert!(books.gauge_line("jaypay_bank_balance_shadow_days{evidence=\"BOTH_MATCH\"} 2.0"));
    assert!(books.gauge_line("jaypay_bank_balance_shadow_days{evidence=\"NEW_DIFFERS\"} 0.0"));
}

#[tokio::test]
async fn an_entry_posted_behind_a_transaction_still_open_is_in_the_tail_and_then_in_the_next_checkpoint()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    let mut still_open = books.owner.pool().begin().await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO ledger_entry (entry_key, recorded_at) \
           VALUES ('top-up-late', '2026-01-09T09:00:00Z'::timestamptz); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
           VALUES ('top-up-late', 'BANK', '', 400), ('top-up-late', 'WALLET', '7', -400)",
    )
    .execute(&mut *still_open)
    .await
    .unwrap();
    books
        .booked_into_the_bank("top-up-behind", "2026-01-10T10:00:00Z", 50)
        .await;

    books.compared_on("", "2026-01-10", 1050).await;
    still_open.commit().await.unwrap();
    books
        .booked_into_the_bank("top-up-2", "2026-01-11T10:00:00Z", 200)
        .await;
    books.compared_on("2026-01-10", "2026-01-11", 1650).await;

    let observations = books.observations().await;
    assert_eq!(
        days_and_evidence(&observations),
        [
            ("2026-01-10", Some("ROOT"), "BOTH_MATCH"),
            ("2026-01-11", Some("INCREMENT"), "BOTH_MATCH")
        ]
    );
    assert_eq!(
        observations[0].tail.as_deref(),
        Some(&[0, 0, 0, 50, 0, 1, 1][..])
    );
    let checkpoints = books.checkpoints().await;
    assert_eq!(checkpoints[0].summed, [0, 0, 0, 1000, 0, 1, 1]);
    assert_eq!(
        checkpoints[1].closed_since.as_deref(),
        Some(&[0, 0, 0, 650, 0, 3, 3][..])
    );
    assert_eq!(checkpoints[1].summed, [0, 0, 0, 1650, 0, 4, 4]);
}

#[tokio::test]
async fn a_checkpoint_that_differs_from_the_whole_ledger_is_new_differs_and_the_day_is_compared_by_the_kept_sums()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;

    books.compared_on("2026-01-10", "2026-01-11", 1000).await;

    let observations = books.observations().await;
    assert_eq!(
        days_and_evidence(&observations)[1],
        ("2026-01-11", Some("INCREMENT"), "NEW_DIFFERS")
    );
    assert_eq!(books.comparisons().await[0]["outcome"], "AGREES");
    books.balances.compare_due_days().await.unwrap();
    assert!(books.gauge_line("jaypay_bank_balance_shadow_days{evidence=\"NEW_DIFFERS\"} 1.0"));
}

#[tokio::test]
async fn a_watermark_behind_the_head_stops_the_checkpoint_until_a_person_looks_and_the_comparison_goes_on()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql("UPDATE bank_balance_checkpoint SET watermark = '999999999999'::xid8")
        .await;

    books.compared_on("2026-01-10", "2026-01-11", 1000).await;
    books.compared_on("2026-01-11", "2026-01-12", 1000).await;

    assert_eq!(
        days_and_evidence(&books.observations().await),
        [
            ("2026-01-10", Some("ROOT"), "BOTH_MATCH"),
            ("2026-01-11", Some("WATERMARK_REGRESSED"), "NOT_COMPARABLE"),
            ("2026-01-12", Some("CHAIN_STOPPED"), "NOT_COMPARABLE")
        ]
    );
    assert_eq!(books.eligibility().await, "WATERMARK_REGRESSED");
    assert_eq!(books.checkpoints().await.len(), 1);
    let compared = books.comparisons().await;
    assert_eq!(compared.len(), 3);
    assert!(
        compared.iter().all(|day| day["outcome"] == "AGREES"),
        "{compared:?}"
    );
    assert!(books.gauge_line(
        "jaypay_bank_balance_checkpoint_eligibility{eligibility=\"WATERMARK_REGRESSED\"} 1.0"
    ));
}

#[tokio::test]
async fn a_cut_off_before_the_head_is_compared_by_the_kept_sums_and_leaves_the_checkpoint_as_it_was()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql("UPDATE bank_balance_checkpoint SET cut_off = '2026-02-01T00:00:00Z'")
        .await;

    books.compared_on("2026-01-10", "2026-01-11", 1000).await;

    assert_eq!(
        days_and_evidence(&books.observations().await)[1],
        ("2026-01-11", Some("CUT_OFF_BEHIND"), "NOT_COMPARABLE")
    );
    assert_eq!(books.eligibility().await, "UNVERIFIED");
    assert_eq!(books.checkpoints().await.len(), 1);
}

#[tokio::test]
async fn another_incarnation_of_the_database_starts_the_checkpoint_again_from_a_root() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;

    books.compared_on("2026-01-10", "2026-01-11", 1000).await;

    assert_eq!(
        days_and_evidence(&books.observations().await)[1],
        ("2026-01-11", Some("ROOT"), "BOTH_MATCH")
    );
    let checkpoints = books.checkpoints().await;
    assert_eq!(checkpoints.len(), 2);
    assert_eq!(checkpoints[1].origin, "REBUILT");
    assert_ne!(checkpoints[1].generation_id, checkpoints[0].generation_id);
}

#[tokio::test]
async fn a_root_of_another_incarnation_passes_an_owed_verification_on_with_the_time_it_was_owed_since()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.verification_owed_again().await;
    books
        .sql(
            "UPDATE bank_balance_checkpoint_state \
               SET verification_owed_since = '2026-01-10T00:00:00Z', revision = revision + 1",
        )
        .await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;

    books.compared_on("2026-01-10", "2026-01-11", 1000).await;

    let (head, owed_for, owed_since): (i64, Option<i64>, Option<String>) = sqlx::query_as(
        "SELECT head_checkpoint_id, verification_owed_for_checkpoint_id, \
           to_char(verification_owed_since AT TIME ZONE 'UTC', 'YYYY-MM-DD') \
         FROM bank_balance_checkpoint_state",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert_eq!(books.checkpoints().await[1].origin, "REBUILT");
    assert_eq!(owed_for, Some(head));
    assert_eq!(owed_since.as_deref(), Some("2026-01-10"));
}

#[tokio::test]
async fn a_shadow_that_cannot_be_read_leaves_the_day_to_the_kept_sums_and_keeps_why() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.sql("DELETE FROM payout_control").await;

    books.compared_on("2026-01-10", "2026-01-11", 1000).await;

    let observations = books.observations().await;
    assert_eq!(
        days_and_evidence(&observations)[1],
        ("2026-01-11", None, "NOT_COMPARABLE")
    );
    assert!(observations[1].failure.is_some(), "{observations:?}");
    let compared = books.comparisons().await;
    assert_eq!(compared[0]["outcome"], "AGREES", "{compared:?}");
    assert_eq!(compared[0]["ledgerBalance"], 1000);
    assert_eq!(books.checkpoints().await.len(), 1);
    assert!(books.gauge_line("jaypay_bank_balance_shadow_failed_days 1.0"));
}

#[tokio::test]
async fn two_instances_comparing_at_once_write_one_root() {
    let books = Books::start().await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 1000, [0, 0, 1000], [0, 0]));
    books
        .booked_into_the_bank("top-up-1", "2026-01-10T10:00:00Z", 1000)
        .await;
    let other = books.other_instance();

    let _ = tokio::join!(books.balances.compare_due_days(), other.compare_due_days());
    let _ = other.compare_due_days().await;

    assert_eq!(books.checkpoints().await.len(), 1);
    assert_eq!(
        days_and_evidence(&books.observations().await),
        [("2026-01-10", Some("ROOT"), "BOTH_MATCH")]
    );
}

#[tokio::test]
async fn a_checkpoint_whose_sums_overflow_is_a_failure_of_the_shadow_and_the_day_is_compared_by_the_kept_sums()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql("UPDATE bank_balance_checkpoint SET summed[4] = 9223372036854775807")
        .await;
    books
        .booked_into_the_bank("top-up-2", "2026-01-11T10:00:00Z", 200)
        .await;

    books.compared_on("2026-01-10", "2026-01-11", 1200).await;

    let observations = books.observations().await;
    assert_eq!(
        days_and_evidence(&observations)[1],
        ("2026-01-11", None, "NOT_COMPARABLE")
    );
    assert!(observations[1].failure.is_some(), "{observations:?}");
    let compared = books.comparisons().await;
    assert_eq!(compared[0]["outcome"], "AGREES", "{compared:?}");
    assert_eq!(compared[0]["ledgerBalance"], 1200);
    assert_eq!(books.checkpoints().await.len(), 1);
}

#[tokio::test]
async fn the_gauges_of_the_comparison_are_counted_though_the_checkpoint_cannot_be_counted() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.sql("DELETE FROM bank_balance_checkpoint_state").await;

    books.compared_on("", "2026-01-10", 900).await;

    assert_eq!(books.comparisons().await[0]["outcome"], "DIFFERENCE_FOUND");
    assert_eq!(
        books.gauge("jaypay_bank_balance_differences_unresolved"),
        "jaypay_bank_balance_differences_unresolved 1.0"
    );
    assert_eq!(
        books.gauge("jaypay_bank_balance_checkpoint_eligibility"),
        ""
    );
}

impl Books {
    async fn instance_of_a_role_that_cannot_read_the_control_of_the_cluster(&self) -> Balances {
        self.sql(
            "CREATE ROLE money_without_the_control LOGIN; \
             GRANT CONNECT ON DATABASE money TO money_without_the_control; \
             GRANT ALL ON ALL TABLES IN SCHEMA public TO money_without_the_control; \
             GRANT ALL ON ALL SEQUENCES IN SCHEMA public TO money_without_the_control; \
             REVOKE EXECUTE ON FUNCTION pg_control_system() FROM PUBLIC; \
             REVOKE EXECUTE ON FUNCTION pg_control_checkpoint() FROM PUBLIC",
        )
        .await;
        let database = self
            ._postgres
            .signed_in_as("money_without_the_control")
            .await;
        let role: String = sqlx::query_scalar("SELECT current_user::text")
            .fetch_one(database.pool())
            .await
            .unwrap();
        assert_eq!(role, "money_without_the_control");
        Self::balances_on(&database, &self.settings, &Metrics::default())
    }
}

#[tokio::test]
async fn a_role_that_cannot_read_the_control_of_the_cluster_keeps_a_checkpoint_on_the_incarnation_alone()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    let restricted = books
        .instance_of_a_role_that_cannot_read_the_control_of_the_cluster()
        .await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 1000, [0, 0, 1000], [0, 0]));

    restricted.compare_due_days().await.unwrap();

    assert_eq!(
        days_and_evidence(&books.observations().await),
        [("2026-01-10", Some("ROOT"), "BOTH_MATCH")]
    );
    let generation: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT system_identifier, timeline FROM bank_balance_generation")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    assert_eq!(generation, (None, None));
}

#[tokio::test]
async fn a_control_of_the_cluster_that_can_no_longer_be_read_stops_the_checkpoint_as_generation_unknown()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    let restricted = books
        .instance_of_a_role_that_cannot_read_the_control_of_the_cluster()
        .await;
    books.banking.answer(
        "2026-01-10",
        reconciled("2026-01-11", 1000, [0, 0, 1000], [0, 0]),
    );

    restricted.compare_due_days().await.unwrap();

    assert_eq!(
        days_and_evidence(&books.observations().await)[1],
        (
            "2026-01-11",
            Some("GENERATION_UNREADABLE"),
            "NOT_COMPARABLE"
        )
    );
    assert_eq!(books.eligibility().await, "GENERATION_UNKNOWN");
    assert_eq!(books.comparisons().await[0]["outcome"], "AGREES");
}

#[tokio::test]
async fn a_stopped_checkpoint_stays_stopped_when_the_generation_changes() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql("UPDATE bank_balance_checkpoint SET watermark = '999999999999'::xid8")
        .await;
    books.compared_on("2026-01-10", "2026-01-11", 1000).await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;

    books.compared_on("2026-01-11", "2026-01-12", 1000).await;

    assert_eq!(
        days_and_evidence(&books.observations().await)[2],
        ("2026-01-12", Some("CHAIN_STOPPED"), "NOT_COMPARABLE")
    );
    assert_eq!(books.eligibility().await, "WATERMARK_REGRESSED");
    assert_eq!(books.checkpoints().await.len(), 1);
}

#[tokio::test]
async fn a_comparison_that_cannot_keep_its_observation_does_not_complete_the_day_and_the_next_one_does()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    let restricted = books
        .instance_of_a_role_that_cannot_read_the_control_of_the_cluster()
        .await;
    books
        .sql("REVOKE INSERT ON bank_balance_observation FROM money_without_the_control")
        .await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 1000, [0, 0, 1000], [0, 0]));
    books
        .booked_into_the_bank("top-up-2", "2026-01-10T10:00:00Z", 7)
        .await;

    assert!(restricted.compare_due_days().await.is_err());
    let not_compared = books.comparisons().await;
    let observed_before = books.observations().await.len();
    let differences_before = books.differences("unresolved").await.len();
    books.compare().await;

    assert_eq!(not_compared.len(), 1);
    assert_eq!(not_compared[0]["outcome"], "LEDGER_NOT_READ");
    assert_eq!(not_compared[0]["attempts"], 1);
    assert_eq!(observed_before, 0);
    assert_eq!(differences_before, 0);
    let compared = books.comparisons().await;
    assert_eq!(compared[0]["outcome"], "DIFFERENCE_FOUND");
    assert_eq!(compared[0]["attempts"], 2);
    assert_eq!(books.observations().await.len(), 1);
    assert_eq!(books.differences("unresolved").await.len(), 1);
}

#[tokio::test]
async fn a_watermark_behind_the_head_stops_the_checkpoint_though_the_cut_off_is_before_the_head() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql(
            "UPDATE bank_balance_checkpoint SET watermark = '999999999999'::xid8, \
               cut_off = '2026-02-01T00:00:00Z'",
        )
        .await;

    books.compared_on("2026-01-10", "2026-01-11", 1000).await;

    assert_eq!(
        days_and_evidence(&books.observations().await)[1],
        ("2026-01-11", Some("WATERMARK_REGRESSED"), "NOT_COMPARABLE")
    );
    assert_eq!(books.eligibility().await, "WATERMARK_REGRESSED");
}

#[tokio::test]
async fn an_incarnation_replaced_between_the_read_of_the_chain_and_the_read_of_the_ledger_fails_the_shadow()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.banking.answer(
        "2026-01-10",
        reconciled("2026-01-11", 1000, [0, 0, 1000], [0, 0]),
    );
    let holder = books.locked("ledger_line").await;

    let (compared, ()) = tokio::join!(books.balances.compare_due_days(), async {
        books.until_a_statement_waits_for("ledger_line").await;
        books
            .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
            .await;
        holder.commit().await.unwrap();
    });

    compared.unwrap();
    let observations = books.observations().await;
    assert_eq!(
        days_and_evidence(&observations)[1],
        ("2026-01-11", None, "NOT_COMPARABLE"),
        "{observations:?}"
    );
    assert!(
        observations[1]
            .failure
            .as_deref()
            .unwrap()
            .contains("incarnation")
    );
    assert_eq!(books.checkpoints().await.len(), 1);
    assert_eq!(books.comparisons().await[0]["outcome"], "AGREES");
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct CheckpointVerification {
    checkpoint_id: i64,
    state: String,
    eligibility_after: Option<String>,
    kept: Vec<i64>,
    counted: Option<Vec<i64>>,
    lines_not_of_their_entry: Option<i64>,
    failure: Option<String>,
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Finding {
    entry_key: String,
    account_type: String,
    amount: i64,
    found_by: String,
    found_in_checkpoint_id: Option<i64>,
    found_by_verification_id: Option<i64>,
}

impl Books {
    async fn checkpoint_verifications(&self) -> Vec<CheckpointVerification> {
        sqlx::query_as(
            "SELECT checkpoint_id, state, eligibility_after, kept, counted, lines_not_of_their_entry, failure \
             FROM bank_balance_checkpoint_verification ORDER BY verification_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn findings(&self) -> Vec<Finding> {
        sqlx::query_as(
            "SELECT entry_key, account_type, amount, found_by, found_in_checkpoint_id, found_by_verification_id \
             FROM bank_balance_integrity_finding ORDER BY line_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn quarantined_from(&self) -> Option<i64> {
        sqlx::query_scalar(
            "SELECT quarantined_from_checkpoint_id FROM bank_balance_checkpoint_state",
        )
        .fetch_one(self.database.pool())
        .await
        .unwrap()
    }

    async fn head(&self) -> Option<i64> {
        sqlx::query_scalar("SELECT head_checkpoint_id FROM bank_balance_checkpoint_state")
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn verification_owed_again(&self) {
        self.sql(
            "UPDATE bank_balance_checkpoint_state \
               SET verification_owed_for_checkpoint_id = head_checkpoint_id, \
                 verification_owed_since = now(), head_standing = 'UNVERIFIED', \
                 eligibility = CASE WHEN eligibility = 'VERIFIED' THEN 'UNVERIFIED' ELSE eligibility END, \
                 revision = revision + 1",
        )
        .await;
    }

    async fn lines_added_later_to(&self, key: &str, lines: &[(&str, &str, i64)]) {
        let mut sql = String::new();
        for (account, owner, amount) in lines {
            sql.push_str(&format!(
                "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
                 VALUES ('{key}', '{account}', '{owner}', {amount}); "
            ));
        }
        self.sql(&sql).await;
    }

    async fn legacy_entry(&self, key: &str, at: &str, amount: i64) {
        self.sql(&format!(
            "ALTER TABLE ledger_entry DROP CONSTRAINT ledger_entry_posted_under_a_transaction_id; \
             ALTER TABLE ledger_line DROP CONSTRAINT ledger_line_posted_under_a_transaction_id; \
             INSERT INTO ledger_entry (entry_key, recorded_at, posting_xid) VALUES ('{key}', '{at}', NULL); \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, posting_xid) \
               VALUES ('{key}', 'BANK', '', {amount}, NULL), ('{key}', 'WALLET', '7', -{amount}, NULL); \
             ALTER TABLE ledger_entry ADD CONSTRAINT ledger_entry_posted_under_a_transaction_id \
               CHECK (posting_xid IS NOT NULL) NOT VALID; \
             ALTER TABLE ledger_line ADD CONSTRAINT ledger_line_posted_under_a_transaction_id \
               CHECK (posting_xid IS NOT NULL) NOT VALID"
        ))
        .await;
    }

    async fn other_database(&self) -> sqlx::PgConnection {
        use sqlx::Connection;
        let url = self._postgres.owner_url.replace("/money", "/postgres");
        sqlx::PgConnection::connect(&url).await.unwrap()
    }
}

#[tokio::test]
async fn a_checkpoint_is_verified_against_the_whole_ledger_at_its_own_watermark_and_cut_off() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .booked_into_the_bank("top-up-late", "2026-01-09T11:00:00Z", 7)
        .await;
    books
        .booked_into_the_bank("top-up-2", "2026-01-10T10:00:00Z", 30)
        .await;

    books.verify().await;

    let verified = books.checkpoint_verifications().await;
    assert_eq!(verified.len(), 1, "{verified:?}");
    assert_eq!(verified[0].checkpoint_id, books.head().await.unwrap());
    assert_eq!(verified[0].state, "VERIFIED");
    assert_eq!(verified[0].counted.as_ref(), Some(&verified[0].kept));
    assert_eq!(verified[0].kept[3], 1000);
    assert_eq!(verified[0].lines_not_of_their_entry, Some(0));
    assert_eq!(verified[0].eligibility_after.as_deref(), Some("VERIFIED"));
    assert_eq!(books.eligibility().await, "VERIFIED");

    books.compared_on("2026-01-10", "2026-01-11", 1037).await;

    assert_eq!(books.eligibility().await, "UNVERIFIED");
}

#[tokio::test]
async fn a_checkpoint_wrong_in_one_category_with_the_same_total_is_quarantined_from_itself() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql("UPDATE bank_balance_checkpoint SET summed[3] = summed[3] + 5, summed[4] = summed[4] - 5")
        .await;
    let corrupted = books.head().await.unwrap();

    books.verify().await;

    let verified = books.checkpoint_verifications().await;
    assert_eq!(verified[0].state, "SUM_MISMATCH", "{verified:?}");
    assert_eq!(books.eligibility().await, "SUM_MISMATCH");
    assert_eq!(books.quarantined_from().await, Some(corrupted));
    assert!(books.gauge_line(
        "jaypay_bank_balance_checkpoint_eligibility{eligibility=\"SUM_MISMATCH\"} 1.0"
    ));

    books.compared_on("2026-01-10", "2026-01-11", 1000).await;
    books.verify().await;

    assert_eq!(books.eligibility().await, "SUM_MISMATCH");
    assert_eq!(books.quarantined_from().await, Some(corrupted));
    assert_eq!(books.head().await, Some(corrupted));
    assert_eq!(books.checkpoints().await.len(), 1);
    assert_eq!(books.comparisons().await[0]["outcome"], "AGREES");
}

#[tokio::test]
async fn a_verification_that_ends_after_the_head_moved_certifies_only_the_checkpoint_it_read() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    let read = books.head().await.unwrap();
    let mut holder = books.locked("bank_balance_checkpoint").await;
    let balances = books.balances.clone();
    let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
    books
        .until_a_statement_waits_for("bank_balance_checkpoint")
        .await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO bank_balance_checkpoint (root_checkpoint_id, built_on_checkpoint_id, origin, \
           watermark, cut_off, generation_id, algorithm_version, summed, closed_since, dated_since, read_at) \
         SELECT checkpoint_id, checkpoint_id, 'INCREMENT', watermark, cut_off + interval '1 day', \
           generation_id, algorithm_version, summed, ARRAY[0,0,0,0,0,0,0], ARRAY[0,0,0,0,0,0,0], now() \
         FROM bank_balance_checkpoint WHERE checkpoint_id = {read}; \
         UPDATE bank_balance_checkpoint_state SET head_checkpoint_id = \
           (SELECT max(checkpoint_id) FROM bank_balance_checkpoint), revision = revision + 1"
    )))
    .execute(&mut *holder)
    .await
    .unwrap();
    holder.commit().await.unwrap();

    verifying.await.unwrap().unwrap();

    let verified = books.checkpoint_verifications().await;
    assert_eq!(verified.len(), 1, "{verified:?}");
    assert_eq!(verified[0].checkpoint_id, read);
    assert_eq!(verified[0].state, "VERIFIED");
    assert_ne!(books.head().await, Some(read));
    assert_eq!(books.eligibility().await, "UNVERIFIED");

    assert_eq!(
        books.balances.verify_sums(VerifyWhen::WhenDue).await,
        Ok(SumsRun::NotDue)
    );
    let verified = books.checkpoint_verifications().await;
    assert_eq!(verified.len(), 2, "{verified:?}");
    assert_eq!(verified[1].checkpoint_id, books.head().await.unwrap());
    assert_eq!(books.eligibility().await, "VERIFIED");
}

#[tokio::test]
async fn a_mismatch_found_after_the_head_moved_quarantines_from_the_checkpoint_it_read() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    let read = books.head().await.unwrap();
    books
        .sql("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    let mut holder = books.locked("bank_balance_checkpoint").await;
    let balances = books.balances.clone();
    let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
    books
        .until_a_statement_waits_for("bank_balance_checkpoint")
        .await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO bank_balance_checkpoint (root_checkpoint_id, built_on_checkpoint_id, origin, \
           watermark, cut_off, generation_id, algorithm_version, summed, closed_since, dated_since, read_at) \
         SELECT checkpoint_id, checkpoint_id, 'INCREMENT', watermark, cut_off + interval '1 day', \
           generation_id, algorithm_version, summed, ARRAY[0,0,0,0,0,0,0], ARRAY[0,0,0,0,0,0,0], now() \
         FROM bank_balance_checkpoint WHERE checkpoint_id = {read}; \
         UPDATE bank_balance_checkpoint_state SET head_checkpoint_id = \
           (SELECT max(checkpoint_id) FROM bank_balance_checkpoint), revision = revision + 1"
    )))
    .execute(&mut *holder)
    .await
    .unwrap();
    holder.commit().await.unwrap();

    verifying.await.unwrap().unwrap();

    assert_eq!(
        books.checkpoint_verifications().await[0].state,
        "SUM_MISMATCH"
    );
    assert_eq!(books.eligibility().await, "SUM_MISMATCH");
    assert_eq!(books.quarantined_from().await, Some(read));
}

#[tokio::test]
async fn a_checkpoint_verification_that_does_not_end_in_time_is_a_failure_of_the_head() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.verify().await;
    assert_eq!(books.eligibility().await, "VERIFIED");
    let holder = books.locked("ledger_line").await;
    let hurried = Books::balances_timed(
        &books.database,
        &books.settings,
        &Metrics::default(),
        BalanceTiming {
            verifies_the_sums_for_at_most: Duration::from_millis(300),
            ..BALANCE_TIMING
        },
    );

    hurried.verify_sums(VerifyWhen::Now).await.unwrap();
    drop(holder);

    let verified = books.checkpoint_verifications().await;
    assert_eq!(verified.len(), 2, "{verified:?}");
    assert_eq!(verified[1].state, "VERIFICATION_FAILED");
    assert!(verified[1].failure.is_some());
    assert_eq!(verified[1].counted, None);
    assert_eq!(books.eligibility().await, "VERIFICATION_FAILED");
}

#[tokio::test]
async fn a_line_added_later_to_a_posted_entry_is_an_integrity_finding_at_the_next_step() {
    for (account, owner) in [
        ("BANK", ""),
        ("RECHARGE_SUSPENSE", "7"),
        ("MERCHANT", "shop-1"),
    ] {
        let books = Books::start().await;
        books
            .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
            .await;
        books.compared_on("", "2026-01-10", 1000).await;
        books
            .lines_added_later_to("top-up-1", &[(account, owner, 5), ("WALLET", "7", -5)])
            .await;

        books.compared_on("2026-01-10", "2026-01-11", 1000).await;

        let findings = books.findings().await;
        assert_eq!(findings.len(), 2, "{account}: {findings:?}");
        assert_eq!(
            findings[0],
            Finding {
                entry_key: "top-up-1".to_owned(),
                account_type: account.to_owned(),
                amount: 5,
                found_by: "STEP".to_owned(),
                found_in_checkpoint_id: books.head().await,
                found_by_verification_id: None,
            }
        );
        assert_eq!(books.eligibility().await, "INTEGRITY_FINDING", "{account}");
        assert!(
            books.gauge_line("jaypay_bank_balance_integrity_findings 2.0"),
            "{account}"
        );

        books.compared_on("2026-01-11", "2026-01-12", 1000).await;
        books.verify().await;

        assert_eq!(books.findings().await.len(), 2, "{account}");
        assert_eq!(books.eligibility().await, "INTEGRITY_FINDING", "{account}");
    }
}

#[tokio::test]
async fn the_verification_finds_a_line_not_of_its_entry_that_no_step_has_closed_yet() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .lines_added_later_to("top-up-1", &[("WALLET", "8", 5), ("WALLET", "7", -5)])
        .await;

    books.verify().await;

    let verified = books.checkpoint_verifications().await;
    assert_eq!(
        verified[0].lines_not_of_their_entry,
        Some(2),
        "{verified:?}"
    );
    let findings = books.findings().await;
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert!(
        findings
            .iter()
            .all(|found| found.found_by == "VERIFICATION"
                && found.found_by_verification_id.is_some())
    );
    assert_eq!(books.eligibility().await, "INTEGRITY_FINDING");
}

#[tokio::test]
async fn entries_of_a_legacy_ledger_without_an_id_are_in_the_prefix_and_in_its_verification() {
    let books = Books::start().await;
    books
        .legacy_entry("legacy-1", "2026-01-08T10:00:00Z", 400)
        .await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 600)
        .await;
    books
        .legacy_entry("legacy-2", "2026-01-10T20:00:00Z", 50)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;

    books.compared_on("2026-01-10", "2026-01-11", 1050).await;
    books.verify().await;

    assert_eq!(
        days_and_evidence(&books.observations().await),
        [
            ("2026-01-10", Some("ROOT"), "BOTH_MATCH"),
            ("2026-01-11", Some("INCREMENT"), "BOTH_MATCH")
        ]
    );
    let checkpoints = books.checkpoints().await;
    assert_eq!(checkpoints[0].summed[5], 2);
    assert_eq!(checkpoints[1].summed[5], 3);
    assert_eq!(checkpoints[1].dated_since.as_ref().unwrap()[5], 1);
    assert_eq!(books.checkpoint_verifications().await[0].state, "VERIFIED");
    assert!(books.findings().await.is_empty());
}

#[tokio::test]
async fn a_prepared_transaction_holds_the_watermark_and_its_entry_joins_the_checkpoint_once_committed()
 {
    let books = Books::start_on(Postgres::start_with_prepared_transactions().await).await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql(
            "BEGIN; \
             INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('prepared-1', '2026-01-10T09:00:00Z'); \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
               VALUES ('prepared-1', 'BANK', '', 50), ('prepared-1', 'WALLET', '7', -50); \
             PREPARE TRANSACTION 'pinned'",
        )
        .await;
    books
        .booked_into_the_bank("top-up-2", "2026-01-10T10:00:00Z", 70)
        .await;

    books.compared_on("2026-01-10", "2026-01-11", 1070).await;

    let observations = books.observations().await;
    assert_eq!(
        days_and_evidence(&observations)[1],
        ("2026-01-11", Some("INCREMENT"), "BOTH_MATCH")
    );
    assert_eq!(
        observations[1].tail.as_ref().unwrap()[5],
        1,
        "{observations:?}"
    );
    let pinned: bool = sqlx::query_scalar(
        "SELECT (SELECT watermark FROM bank_balance_checkpoint ORDER BY checkpoint_id DESC LIMIT 1) \
           <= (SELECT transaction::text::xid8 FROM pg_prepared_xacts WHERE gid = 'pinned')",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert!(pinned);

    books.sql("COMMIT PREPARED 'pinned'").await;
    books.compared_on("2026-01-11", "2026-01-12", 1120).await;
    books.verify().await;

    let observations = books.observations().await;
    assert_eq!(
        days_and_evidence(&observations)[2],
        ("2026-01-12", Some("INCREMENT"), "BOTH_MATCH")
    );
    assert_eq!(observations[2].tail.as_ref().unwrap()[5], 0);
    assert_eq!(books.checkpoints().await[2].summed[5], 3);
    assert_eq!(books.checkpoint_verifications().await[0].state, "VERIFIED");
}

#[tokio::test]
async fn a_transaction_open_in_another_database_holds_the_watermark_and_the_day_still_adds_up() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    let mut elsewhere = books.other_database().await;
    sqlx::raw_sql("BEGIN; SELECT pg_current_xact_id()")
        .execute(&mut elsewhere)
        .await
        .unwrap();
    books
        .booked_into_the_bank("top-up-2", "2026-01-10T10:00:00Z", 70)
        .await;

    books.compared_on("2026-01-10", "2026-01-11", 1070).await;

    let observations = books.observations().await;
    assert_eq!(
        days_and_evidence(&observations)[1],
        ("2026-01-11", Some("INCREMENT"), "BOTH_MATCH")
    );
    assert_eq!(
        observations[1].tail.as_ref().unwrap()[5],
        1,
        "{observations:?}"
    );

    sqlx::raw_sql("COMMIT")
        .execute(&mut elsewhere)
        .await
        .unwrap();
    books.compared_on("2026-01-11", "2026-01-12", 1070).await;

    let observations = books.observations().await;
    assert_eq!(
        observations[2].tail.as_ref().unwrap()[5],
        0,
        "{observations:?}"
    );
    assert_eq!(books.checkpoints().await[2].summed[5], 2);
}

#[tokio::test]
async fn a_database_restored_into_another_cluster_or_promoted_starts_the_checkpoint_again_from_a_root()
 {
    for (what, changed) in [
        (
            "restored with the incarnation copied",
            "system_identifier = '1'",
        ),
        ("promoted to a new timeline", "timeline = timeline - 1"),
    ] {
        let books = Books::start().await;
        books
            .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
            .await;
        books.compared_on("", "2026-01-10", 1000).await;
        books.verify().await;
        let before = books.head().await;
        books
            .sql(&format!("UPDATE bank_balance_generation SET {changed}"))
            .await;

        books.compared_on("2026-01-10", "2026-01-11", 1000).await;

        assert_eq!(
            days_and_evidence(&books.observations().await)[1],
            ("2026-01-11", Some("ROOT"), "BOTH_MATCH"),
            "{what}"
        );
        let checkpoints = books.checkpoints().await;
        assert_eq!(checkpoints.len(), 2, "{what}");
        assert_eq!(checkpoints[1].origin, "REBUILT", "{what}");
        assert_ne!(
            checkpoints[1].generation_id, checkpoints[0].generation_id,
            "{what}"
        );
        assert_ne!(books.head().await, before, "{what}");
        assert_eq!(books.eligibility().await, "UNVERIFIED", "{what}");
    }
}

#[tokio::test]
async fn a_verification_keeps_the_lines_not_of_their_entry_that_an_earlier_one_left_over() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             SELECT 'top-up-1', 'WALLET', '8', 1 FROM generate_series(1, 1002)",
        )
        .await;

    books.verify().await;
    assert_eq!(books.findings().await.len(), 1000);
    books.verify().await;

    assert_eq!(books.findings().await.len(), 1002);
    let verified = books.checkpoint_verifications().await;
    assert_eq!(
        verified[1].lines_not_of_their_entry,
        Some(1002),
        "{verified:?}"
    );
}

#[tokio::test]
async fn a_mismatch_counted_again_holds_though_the_scan_of_the_lines_does_not_end() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    let corrupted = books.head().await.unwrap();
    let holder = books.locked("bank_balance_integrity_finding").await;
    let hurried = Books::balances_timed(
        &books.database,
        &books.settings,
        &Metrics::default(),
        BalanceTiming {
            verifies_the_sums_for_at_most: Duration::from_secs(2),
            ..BALANCE_TIMING
        },
    );
    let verifying = tokio::spawn(async move { hurried.verify_sums(VerifyWhen::Now).await });
    books
        .until(
            "the verification written while the findings stay locked",
            "SELECT EXISTS (SELECT 1 FROM bank_balance_checkpoint_verification)",
        )
        .await;
    drop(holder);

    verifying.await.unwrap().unwrap();

    let verified = books.checkpoint_verifications().await;
    assert_eq!(verified[0].state, "SUM_MISMATCH", "{verified:?}");
    assert_eq!(verified[0].lines_not_of_their_entry, None);
    assert_eq!(books.eligibility().await, "SUM_MISMATCH");
    assert_eq!(books.quarantined_from().await, Some(corrupted));
}

#[tokio::test]
async fn lines_unseen_stay_while_a_scan_does_not_end_and_a_scan_that_ends_clears_them() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql(
            "UPDATE bank_balance_checkpoint_state SET lines_unseen = 1, \
               eligibility = 'INTEGRITY_FINDING', revision = revision + 1",
        )
        .await;
    let unseen = || async {
        sqlx::query_scalar::<_, i64>("SELECT lines_unseen FROM bank_balance_checkpoint_state")
            .fetch_one(books.database.pool())
            .await
            .unwrap()
    };
    let holder = books.locked("bank_balance_integrity_finding").await;
    let hurried = Books::balances_timed(
        &books.database,
        &books.settings,
        &Metrics::default(),
        BalanceTiming {
            verifies_the_sums_for_at_most: Duration::from_secs(2),
            ..BALANCE_TIMING
        },
    );
    let verifying = tokio::spawn(async move { hurried.verify_sums(VerifyWhen::Now).await });
    books
        .until(
            "the verification written while the findings stay locked",
            "SELECT EXISTS (SELECT 1 FROM bank_balance_checkpoint_verification)",
        )
        .await;
    drop(holder);
    verifying.await.unwrap().unwrap();

    assert_eq!(
        books.checkpoint_verifications().await[0].lines_not_of_their_entry,
        None
    );
    assert_eq!(unseen().await, 1);
    assert_eq!(books.eligibility().await, "INTEGRITY_FINDING");

    books.verify().await;

    assert_eq!(unseen().await, 0);
    assert_eq!(books.eligibility().await, "VERIFIED");
}

#[tokio::test]
async fn a_comparison_counts_the_lines_no_finding_holds_that_its_watermark_does_not_close() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    let mut elsewhere = books.other_database().await;
    sqlx::raw_sql("BEGIN; SELECT pg_current_xact_id()")
        .execute(&mut elsewhere)
        .await
        .unwrap();
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 5), ("WALLET", "7", -5)])
        .await;
    let unseen = || async {
        sqlx::query_scalar::<_, i64>("SELECT lines_unseen FROM bank_balance_checkpoint_state")
            .fetch_one(books.database.pool())
            .await
            .unwrap()
    };

    books.compared_on("2026-01-10", "2026-01-11", 1000).await;

    assert!(books.findings().await.is_empty());
    assert_eq!(unseen().await, 2);
    assert_eq!(books.eligibility().await, "INTEGRITY_FINDING");

    sqlx::raw_sql("COMMIT")
        .execute(&mut elsewhere)
        .await
        .unwrap();
    books.compared_on("2026-01-11", "2026-01-12", 1000).await;

    assert_eq!(books.findings().await.len(), 2);
    assert_eq!(unseen().await, 0);
}

#[tokio::test]
async fn a_verification_scans_again_the_lines_added_after_its_scan_once_the_state_moved() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.verify().await;
    books.verification_owed_again().await;
    let verified = books.checkpoint_verifications().await.len();
    let mut comparison = books.owner.pool().begin().await.unwrap();
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison')), \
           pg_advisory_xact_lock(hashtext('bank_balance_sum_verification'))",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    let balances = books.balances.clone();
    let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    assert_eq!(books.checkpoint_verifications().await.len(), verified);
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 5), ("WALLET", "7", -5)])
        .await;
    sqlx::query("UPDATE bank_balance_checkpoint_state SET revision = revision + 1")
        .execute(&mut *comparison)
        .await
        .unwrap();
    comparison.commit().await.unwrap();
    verifying.await.unwrap().unwrap();

    let state: (String, i64) =
        sqlx::query_as("SELECT eligibility, lines_unseen FROM bank_balance_checkpoint_state")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    assert_eq!(state, ("INTEGRITY_FINDING".to_owned(), 0));
    assert_eq!(books.findings().await.len(), 2);
    let recorded: Option<i64> = sqlx::query_scalar(
        "SELECT lines_unseen FROM bank_balance_checkpoint_verification \
         ORDER BY verification_id DESC LIMIT 1",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert_eq!(recorded, Some(0));
}

#[tokio::test]
async fn a_mismatch_a_verification_read_before_a_comparison_moved_the_head_quarantines_the_checkpoint_it_read()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.verify().await;
    let read: i64 =
        sqlx::query_scalar("SELECT head_checkpoint_id FROM bank_balance_checkpoint_state")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    books
        .sql("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.verification_owed_again().await;
    let mut comparison = books.owner.pool().begin().await.unwrap();
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison')), \
           pg_advisory_xact_lock(hashtext('bank_balance_sum_verification'))",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    let balances = books.balances.clone();
    let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "WITH next AS ( \
           INSERT INTO bank_balance_checkpoint (root_checkpoint_id, built_on_checkpoint_id, origin, \
             watermark, cut_off, generation_id, algorithm_version, summed, closed_since, \
             dated_since, read_at) \
           SELECT coalesce(root_checkpoint_id, checkpoint_id), checkpoint_id, 'INCREMENT', \
             watermark, cut_off, generation_id, algorithm_version, \
             summed[1:3] || ARRAY[summed[4] - 5] || summed[5:7], \
             '{{0,0,0,0,0,0,0}}', '{{0,0,0,0,0,0,0}}', read_at \
           FROM bank_balance_checkpoint WHERE checkpoint_id = {read} \
           RETURNING checkpoint_id) \
         UPDATE bank_balance_checkpoint_state SET head_checkpoint_id = (SELECT checkpoint_id FROM next), \
           verification_owed_for_checkpoint_id = (SELECT checkpoint_id FROM next), \
           revision = revision + 1"
    )))
    .execute(&mut *comparison)
    .await
    .unwrap();
    comparison.commit().await.unwrap();
    verifying.await.unwrap().unwrap();

    let quarantined: Option<i64> = sqlx::query_scalar(
        "SELECT quarantined_from_checkpoint_id FROM bank_balance_checkpoint_state",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert_eq!(quarantined, Some(read));
    assert_eq!(books.eligibility().await, "SUM_MISMATCH");
}

#[tokio::test]
async fn a_scan_again_under_the_lock_that_does_not_end_in_its_bound_keeps_what_the_first_scan_found_and_the_mismatch_holds()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books
        .sql(
            "INSERT INTO ledger_entry (entry_key, recorded_at) \
             SELECT 'move-' || n, '2026-01-09T11:00:00Z'::timestamptz FROM generate_series(1, 50000) n; \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             SELECT 'move-' || n, 'WALLET', side.owner, side.amount \
             FROM generate_series(1, 50000) n, (VALUES ('7', 1), ('8', -1)) side (owner, amount)",
        )
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.verify().await;
    let read: i64 =
        sqlx::query_scalar("SELECT head_checkpoint_id FROM bank_balance_checkpoint_state")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    books
        .sql("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 5), ("WALLET", "7", -5)])
        .await;
    books.verification_owed_again().await;
    let hurried = Books::balances_timed(
        &books.database,
        &books.settings,
        &books.metrics,
        BalanceTiming {
            reads_the_ledger_for_at_most: Duration::from_millis(2),
            ..BALANCE_TIMING
        },
    );
    let mut comparison = books.owner.pool().begin().await.unwrap();
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison')), \
           pg_advisory_xact_lock(hashtext('bank_balance_sum_verification'))",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    let verifying = tokio::spawn(async move { hurried.verify_sums(VerifyWhen::Now).await });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 7), ("WALLET", "7", -7)])
        .await;
    sqlx::query("UPDATE bank_balance_checkpoint_state SET revision = revision + 1")
        .execute(&mut *comparison)
        .await
        .unwrap();
    comparison.commit().await.unwrap();
    verifying.await.unwrap().unwrap();

    assert_eq!(books.findings().await.len(), 2);
    let quarantined: Option<i64> = sqlx::query_scalar(
        "SELECT quarantined_from_checkpoint_id FROM bank_balance_checkpoint_state",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert_eq!(quarantined, Some(read));
}

#[tokio::test]
async fn a_scan_again_under_the_lock_that_does_not_end_in_its_bound_keeps_the_unseen_lines_the_state_counted_since()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books
        .sql(
            "INSERT INTO ledger_entry (entry_key, recorded_at) \
             SELECT 'move-' || n, '2026-01-09T11:00:00Z'::timestamptz FROM generate_series(1, 50000) n; \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             SELECT 'move-' || n, 'WALLET', side.owner, side.amount \
             FROM generate_series(1, 50000) n, (VALUES ('7', 1), ('8', -1)) side (owner, amount)",
        )
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.verify().await;
    books
        .sql("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.verification_owed_again().await;
    let hurried = Books::balances_timed(
        &books.database,
        &books.settings,
        &books.metrics,
        BalanceTiming {
            reads_the_ledger_for_at_most: Duration::from_millis(2),
            ..BALANCE_TIMING
        },
    );
    let mut comparison = books.owner.pool().begin().await.unwrap();
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison')), \
           pg_advisory_xact_lock(hashtext('bank_balance_sum_verification'))",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    let verifying = tokio::spawn(async move { hurried.verify_sums(VerifyWhen::Now).await });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    sqlx::query(
        "UPDATE bank_balance_checkpoint_state SET lines_unseen = 3, \
           eligibility = 'INTEGRITY_FINDING', revision = revision + 1",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    comparison.commit().await.unwrap();
    verifying.await.unwrap().unwrap();

    let unseen: i64 = sqlx::query_scalar("SELECT lines_unseen FROM bank_balance_checkpoint_state")
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    assert_eq!(unseen, 3);
    assert_eq!(books.eligibility().await, "INTEGRITY_FINDING");
}

#[tokio::test]
async fn a_scan_again_under_the_lock_that_does_not_end_in_its_bound_keeps_the_unseen_lines_the_state_counted_beside_the_findings_written_since()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books
        .sql(
            "INSERT INTO ledger_entry (entry_key, recorded_at) \
             SELECT 'move-' || n, '2026-01-09T11:00:00Z'::timestamptz FROM generate_series(1, 50000) n; \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             SELECT 'move-' || n, 'WALLET', side.owner, side.amount \
             FROM generate_series(1, 50000) n, (VALUES ('7', 1), ('8', -1)) side (owner, amount)",
        )
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.verify().await;
    books
        .sql("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 5), ("WALLET", "7", -5)])
        .await;
    books.verification_owed_again().await;
    let hurried = Books::balances_timed(
        &books.database,
        &books.settings,
        &books.metrics,
        BalanceTiming {
            reads_the_ledger_for_at_most: Duration::from_millis(2),
            ..BALANCE_TIMING
        },
    );
    let mut comparison = books.owner.pool().begin().await.unwrap();
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison')), \
           pg_advisory_xact_lock(hashtext('bank_balance_sum_verification'))",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    let verifying = tokio::spawn(async move { hurried.verify_sums(VerifyWhen::Now).await });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    sqlx::raw_sql(
        "INSERT INTO bank_balance_integrity_finding (line_id, entry_key, account_type, amount, \
           line_posting_xid, entry_posting_xid, found_by) \
         SELECT line.line_id, line.entry_key, line.account_type, line.amount, line.posting_xid, \
           entry.posting_xid, 'VERIFICATION' \
         FROM ledger_line line JOIN ledger_entry entry USING (entry_key) \
         WHERE line.posting_xid IS DISTINCT FROM entry.posting_xid; \
         UPDATE bank_balance_checkpoint_state SET lines_unseen = 3, \
           eligibility = 'INTEGRITY_FINDING', revision = revision + 1",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    comparison.commit().await.unwrap();
    verifying.await.unwrap().unwrap();

    let unseen: i64 = sqlx::query_scalar("SELECT lines_unseen FROM bank_balance_checkpoint_state")
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    assert_eq!(unseen, 3);
    assert_eq!(books.eligibility().await, "INTEGRITY_FINDING");
}

#[tokio::test]
async fn a_verification_whose_scan_the_state_moved_past_scans_again_under_the_lock_and_writes_the_lines_as_findings()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.verify().await;
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 5), ("WALLET", "7", -5)])
        .await;
    books.verification_owed_again().await;
    let verified = books.checkpoint_verifications().await.len();
    let mut comparison = books.owner.pool().begin().await.unwrap();
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison')), \
           pg_advisory_xact_lock(hashtext('bank_balance_sum_verification'))",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    let balances = books.balances.clone();
    let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    sqlx::query("UPDATE bank_balance_checkpoint_state SET revision = revision + 1")
        .execute(&mut *comparison)
        .await
        .unwrap();
    comparison.commit().await.unwrap();
    verifying.await.unwrap().unwrap();

    assert_eq!(books.findings().await.len(), 2);
    let unseen: i64 = sqlx::query_scalar("SELECT lines_unseen FROM bank_balance_checkpoint_state")
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    assert_eq!(unseen, 0);
    assert_eq!(books.eligibility().await, "INTEGRITY_FINDING");
    assert_eq!(books.checkpoint_verifications().await.len(), verified + 1);
}

#[tokio::test]
async fn a_verification_whose_scan_the_state_moved_past_does_not_count_again_the_lines_another_wrote_as_findings()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.verify().await;
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 5), ("WALLET", "7", -5)])
        .await;
    books.verification_owed_again().await;
    let mut comparison = books.owner.pool().begin().await.unwrap();
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison')), \
           pg_advisory_xact_lock(hashtext('bank_balance_sum_verification'))",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    let balances = books.balances.clone();
    let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    sqlx::query(
        "INSERT INTO bank_balance_integrity_finding (line_id, entry_key, line_posting_xid, \
           entry_posting_xid, account_type, amount, found_by) \
         SELECT line.line_id, line.entry_key, line.posting_xid, entry.posting_xid, \
           line.account_type, line.amount, 'REVISION' \
         FROM ledger_line line JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
         WHERE line.posting_xid IS DISTINCT FROM entry.posting_xid",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE bank_balance_checkpoint_state SET eligibility = 'INTEGRITY_FINDING', \
           revision = revision + 1",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    comparison.commit().await.unwrap();
    verifying.await.unwrap().unwrap();

    assert_eq!(books.findings().await.len(), 2);
    let unseen: i64 = sqlx::query_scalar("SELECT lines_unseen FROM bank_balance_checkpoint_state")
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    assert_eq!(unseen, 0);
    assert_eq!(books.eligibility().await, "INTEGRITY_FINDING");
}

#[tokio::test]
async fn a_verification_whose_scan_the_state_moved_past_still_records_a_mismatch_it_found() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.verify().await;
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 5), ("WALLET", "7", -5)])
        .await;
    books.verification_owed_again().await;
    books
        .sql("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    let verified = books.checkpoint_verifications().await.len();
    let mut comparison = books.owner.pool().begin().await.unwrap();
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison')), \
           pg_advisory_xact_lock(hashtext('bank_balance_sum_verification'))",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    let balances = books.balances.clone();
    let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    sqlx::query(
        "UPDATE bank_balance_checkpoint_state SET lines_unseen = 2, \
           eligibility = 'INTEGRITY_FINDING', revision = revision + 1",
    )
    .execute(&mut *comparison)
    .await
    .unwrap();
    comparison.commit().await.unwrap();
    verifying.await.unwrap().unwrap();

    assert_eq!(books.checkpoint_verifications().await.len(), verified + 1);
    let quarantined: Option<i64> = sqlx::query_scalar(
        "SELECT quarantined_from_checkpoint_id FROM bank_balance_checkpoint_state",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert!(quarantined.is_some());
}

#[tokio::test]
async fn a_head_that_owes_a_verification_cannot_be_verified() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.verify().await;
    assert_eq!(books.eligibility().await, "VERIFIED");

    let refused = books
        .sql_fails(
            "UPDATE bank_balance_checkpoint_state \
               SET verification_owed_for_checkpoint_id = head_checkpoint_id, \
                 verification_owed_since = now()",
        )
        .await;

    assert!(
        refused.contains("bank_balance_checkpoint_state_owes_a_verification_of_its_head"),
        "{refused}"
    );
}

#[tokio::test]
async fn a_verification_cannot_be_owed_without_a_head() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.verification_owed_again().await;

    let refused = books
        .sql_fails("UPDATE bank_balance_checkpoint_state SET head_checkpoint_id = NULL")
        .await;

    assert!(
        refused.contains("bank_balance_checkpoint_state_owes_a_verification_of_its_head"),
        "{refused}"
    );
}

#[tokio::test]
async fn the_checkpoint_is_read_only_by_a_staff_member_named_by_a_console() {
    let books = Books::start().await;
    let url = format!("{}/ledger/bank-balance/checkpoint", books.service);
    let overlong_service = "s".repeat(65);
    let overlong_staff = "k".repeat(201);
    for (header, value) in [
        (None, ""),
        (Some("x-jaypay-service"), "payment-service"),
        (Some("x-jaypay-service"), overlong_service.as_str()),
        (Some("x-jaypay-customer-site"), "shop"),
        (Some("x-jaypay-staff"), overlong_staff.as_str()),
    ] {
        let mut asked = books.client.get(&url);
        if let Some(header) = header {
            asked = asked.header(header, value);
        }
        if header.is_some_and(|header| header != "x-jaypay-staff") {
            asked = asked.header("x-jaypay-staff", STAFF);
        }
        let response = asked.send().await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{header:?}");
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["error"], "STAFF_NOT_NAMED", "{header:?}");
    }

    books.checkpoint_answer().await;
}

#[tokio::test]
async fn the_owed_works_page_oldest_first_without_a_gap_and_the_checkpoint_counts_them_all() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql(
            "INSERT INTO bank_balance_coverage_obligation (generation_id, algorithm_version, reason, \
               first_day, last_day, next_day) \
             SELECT generation_id, 1, 'ABANDONED_HISTORY', '2026-01-10', '2026-01-10', '2026-01-10' \
             FROM bank_balance_checkpoint_state, generate_series(1, 3)",
        )
        .await;
    books
        .sql(
            "INSERT INTO bank_balance_coverage_obligation (generation_id, algorithm_version, reason, \
               first_day, last_day, next_day, created_at) \
             SELECT generation_id, 1, 'ABANDONED_HISTORY', '2026-01-10', '2026-01-10', '2026-01-10', \
               '2026-01-01T00:00:00Z' \
             FROM bank_balance_checkpoint_state",
        )
        .await;
    let works = "/ledger/bank-balance/checkpoint/works";

    let (status, first) = books.get(&format!("{works}?size=2")).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["total"], 4, "{first}");
    assert_eq!(
        first["works"][0]["since"], "2026-01-01T00:00:00Z",
        "{first}"
    );
    assert_eq!(first["works"].as_array().unwrap().len(), 2, "{first}");
    let after = first["nextAfter"].as_str().unwrap().to_owned();
    let (status, second) = books.get(&format!("{works}?size=2&after={after}")).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["nextAfter"], Value::Null, "{second}");
    let mut seen: Vec<i64> = first["works"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second["works"].as_array().unwrap())
        .map(|work| work["id"].as_i64().unwrap())
        .collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), 4, "{first} {second}");

    let answer = books.checkpoint_answer().await;
    assert_eq!(answer["worksOpen"], 4, "{answer}");
    assert_eq!(answer.get("works"), None, "{answer}");

    for refused in [
        "?before=1",
        "?after=1",
        "?after=1.COVERAGE",
        "?size=0",
        "?size=201",
    ] {
        let (status, body) = books.get(&format!("{works}{refused}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused} {body}");
        assert_eq!(body["error"], "INVALID_QUEUE_PAGE", "{refused} {body}");
    }
    let response = books
        .client
        .get(format!("{}{works}", books.service))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["error"], "STAFF_NOT_NAMED");
}

#[tokio::test]
async fn two_instances_verifying_at_once_verify_the_checkpoint_once() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    let holder = books.locked("bank_balance_checkpoint").await;
    let balances = books.balances.clone();
    let first = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
    books
        .until_a_statement_waits_for("bank_balance_checkpoint")
        .await;

    books
        .other_instance()
        .verify_sums(VerifyWhen::Now)
        .await
        .unwrap();
    drop(holder);
    first.await.unwrap().unwrap();

    let verified = books.checkpoint_verifications().await;
    assert_eq!(verified.len(), 1, "{verified:?}");
    assert_eq!(verified[0].state, "VERIFIED", "{verified:?}");
}

#[tokio::test]
async fn a_step_keeps_the_lines_not_of_their_entry_that_an_earlier_step_left_over() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             SELECT 'top-up-1', 'WALLET', '8', 1 FROM generate_series(1, 1002)",
        )
        .await;

    books.compared_on("2026-01-10", "2026-01-11", 1000).await;
    assert_eq!(books.findings().await.len(), 1000);
    books.compared_on("2026-01-11", "2026-01-12", 1000).await;

    assert_eq!(books.findings().await.len(), 1002);
}

#[tokio::test]
async fn a_checkpoint_verification_kept_from_its_write_by_a_comparison_runs_again_at_the_next_look()
{
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    let hurried = Arc::new(Books::balances_timed(
        &books.database,
        &books.settings,
        &books.metrics,
        BalanceTiming {
            a_verification_waits_for_a_comparison_for_at_most: Duration::from_millis(300),
            ..BALANCE_TIMING
        },
    ));
    let holder = books.locked("bank_balance_checkpoint").await;
    let waiting = hurried.clone();
    let verifying = tokio::spawn(async move { waiting.verify_sums(VerifyWhen::Now).await });
    books
        .until_a_statement_waits_for("bank_balance_checkpoint")
        .await;
    let comparison = books.holding_the_lock_of_the_comparison().await;
    drop(holder);

    let ran = verifying.await.unwrap();
    assert_eq!(ran, Ok(SumsRun::Ended(SumsState::Verified)));
    assert!(books.checkpoint_verifications().await.is_empty());
    comparison.rollback().await.unwrap();

    assert_eq!(
        hurried.verify_sums(VerifyWhen::Now.after(&ran)).await,
        Ok(SumsRun::NotDue)
    );
    let verified = books.checkpoint_verifications().await;
    assert_eq!(verified.len(), 1, "{verified:?}");
    assert_eq!(verified[0].state, "VERIFIED");
}

#[tokio::test]
async fn a_checkpoint_verification_that_found_another_instance_verifying_runs_again_at_the_next_look()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    let mut another = books.owner.pool().begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('bank_balance_checkpoint_verification'))")
        .execute(&mut *another)
        .await
        .unwrap();

    let ran = books.balances.verify_sums(VerifyWhen::Now).await;
    assert_eq!(ran, Ok(SumsRun::Ended(SumsState::Verified)));
    assert!(books.checkpoint_verifications().await.is_empty());
    another.rollback().await.unwrap();

    assert_eq!(
        books
            .balances
            .verify_sums(VerifyWhen::Now.after(&ran))
            .await,
        Ok(SumsRun::NotDue)
    );
    let verified = books.checkpoint_verifications().await;
    assert_eq!(verified.len(), 1, "{verified:?}");
}

#[tokio::test]
async fn a_checkpoint_failure_kept_from_its_write_by_a_comparison_writes_nothing_and_runs_again_at_the_next_look()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    let hurried = Arc::new(Books::balances_timed(
        &books.database,
        &books.settings,
        &books.metrics,
        BalanceTiming {
            verifies_the_sums_for_at_most: Duration::from_millis(300),
            a_verification_waits_for_a_comparison_for_at_most: Duration::from_millis(300),
            ..BALANCE_TIMING
        },
    ));
    let holder = books.locked("bank_balance_checkpoint").await;
    let waiting = hurried.clone();
    let verifying = tokio::spawn(async move { waiting.verify_sums(VerifyWhen::Now).await });
    books
        .until_a_statement_waits_for("bank_balance_checkpoint")
        .await;
    let lines = books.locked("ledger_line").await;
    let comparison = books.holding_the_lock_of_the_comparison().await;
    drop(holder);

    let ran = verifying.await.unwrap();
    assert_eq!(ran, Ok(SumsRun::Ended(SumsState::Verified)));
    assert!(books.checkpoint_verifications().await.is_empty());
    lines.rollback().await.unwrap();
    comparison.rollback().await.unwrap();

    assert_eq!(
        hurried.verify_sums(VerifyWhen::Now.after(&ran)).await,
        Ok(SumsRun::NotDue)
    );
    let verified = books.checkpoint_verifications().await;
    assert_eq!(verified.len(), 1, "{verified:?}");
    assert_eq!(verified[0].state, "VERIFIED");
}

#[tokio::test]
async fn a_checkpoint_verification_an_instance_left_undone_is_run_by_another_at_its_next_look() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    let mut another = books.owner.pool().begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('bank_balance_checkpoint_verification'))")
        .execute(&mut *another)
        .await
        .unwrap();
    let ran = books.balances.verify_sums(VerifyWhen::Now).await;
    assert_eq!(ran, Ok(SumsRun::Ended(SumsState::Verified)));
    another.rollback().await.unwrap();

    assert_eq!(
        books
            .other_instance()
            .verify_sums(VerifyWhen::Now.after(&ran))
            .await,
        Ok(SumsRun::NotDue)
    );

    let verified = books.checkpoint_verifications().await;
    assert_eq!(verified.len(), 1, "{verified:?}");
    assert_eq!(verified[0].state, "VERIFIED");
    assert_eq!(
        books
            .other_instance()
            .verify_sums(VerifyWhen::WhenDue)
            .await,
        Ok(SumsRun::NotDue)
    );
    assert_eq!(books.checkpoint_verifications().await.len(), 1);
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Original {
    day: String,
    completion_mode: Option<String>,
    chain: Option<String>,
    trusted: bool,
}

impl Books {
    async fn originals(&self) -> Vec<Original> {
        sqlx::query_as(
            "SELECT comparison.day::text, comparison.completion_mode, observation.chain, \
               observation.baseline_generation_id IS NOT NULL AS trusted \
             FROM bank_balance_comparison comparison \
             LEFT JOIN bank_balance_observation observation \
               ON observation.observation_id = comparison.observation_id \
             ORDER BY comparison.day",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn checkpoint_stopped(&self) {
        self.sql("UPDATE bank_balance_checkpoint_state SET eligibility = 'WATERMARK_REGRESSED', history_stopped = 'WATERMARK_REGRESSED'")
            .await;
    }
}

fn original(day: &str, chain: &str, trusted: bool) -> Original {
    Original {
        day: day.to_owned(),
        completion_mode: Some("LEGACY_WITH_SHADOW".to_owned()),
        chain: Some(chain.to_owned()),
        trusted,
    }
}

#[tokio::test]
async fn each_completed_day_is_bound_to_the_one_observation_written_with_it() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.compared_on("2026-01-10", "2026-01-11", 1000).await;
    books.compared_on("2026-01-11", "2026-01-12", 1000).await;

    let bound: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT comparison.day::text, \
           (SELECT count(*) FROM bank_balance_observation seen WHERE seen.day = comparison.day), \
           (SELECT count(*) FROM bank_balance_observation seen \
             WHERE seen.observation_id = comparison.observation_id AND seen.day = comparison.day \
               AND seen.cut_off = comparison.cut_off AND seen.mode = comparison.completion_mode) \
         FROM bank_balance_comparison comparison ORDER BY comparison.day",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        bound,
        [
            ("2026-01-10".to_owned(), 1, 1),
            ("2026-01-11".to_owned(), 1, 1),
            ("2026-01-12".to_owned(), 1, 1)
        ]
    );
    assert_eq!(
        books.originals().await,
        [
            original("2026-01-10", "ROOT", true),
            original("2026-01-11", "INCREMENT", true),
            original("2026-01-12", "INCREMENT", true)
        ]
    );
}

#[tokio::test]
async fn a_stopped_checkpoint_trusts_its_generation_only_when_it_read_the_same_one() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.checkpoint_stopped().await;
    books.compared_on("2026-01-10", "2026-01-11", 1000).await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;

    books.compared_on("2026-01-11", "2026-01-12", 1000).await;

    assert_eq!(
        books.originals().await,
        [
            original("2026-01-10", "ROOT", true),
            original("2026-01-11", "CHAIN_STOPPED", true),
            original("2026-01-12", "CHAIN_STOPPED", false)
        ]
    );
}

#[tokio::test]
async fn a_stopped_checkpoint_that_cannot_read_its_generation_any_more_trusts_nothing() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.checkpoint_stopped().await;
    let restricted = books
        .instance_of_a_role_that_cannot_read_the_control_of_the_cluster()
        .await;
    books.banking.answer(
        "2026-01-10",
        reconciled("2026-01-11", 1000, [0, 0, 1000], [0, 0]),
    );

    restricted.compare_due_days().await.unwrap();

    assert_eq!(
        books.originals().await,
        [
            original("2026-01-10", "ROOT", true),
            original("2026-01-11", "CHAIN_STOPPED", false)
        ]
    );
}

#[tokio::test]
async fn a_watermark_behind_the_last_trusted_original_is_not_trusted_though_it_is_past_the_head() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.checkpoint_stopped().await;
    books.compared_on("2026-01-10", "2026-01-11", 1000).await;
    books
        .sql(
            "UPDATE bank_balance_observation SET observed_watermark = '999999999999'::xid8 \
             WHERE day = '2026-01-11'",
        )
        .await;

    books.compared_on("2026-01-11", "2026-01-12", 1000).await;

    let behind_the_head: bool = sqlx::query_scalar(
        "SELECT observation.observed_watermark < checkpoint.watermark \
         FROM bank_balance_observation observation, bank_balance_checkpoint checkpoint \
         WHERE observation.day = '2026-01-12'",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert!(!behind_the_head);
    assert_eq!(
        books.originals().await,
        [
            original("2026-01-10", "ROOT", true),
            original("2026-01-11", "CHAIN_STOPPED", true),
            original("2026-01-12", "CHAIN_STOPPED", false)
        ]
    );
}

const ACTIVATED_BY_A_NEWER_RELEASE: &str = "\
INSERT INTO bank_balance_checkpoint_activation (generation_id, algorithm_version, \
  head_checkpoint_id, state_revision, observation_ids, drills, activated_by, reason, request_id) \
SELECT generation_id, algorithm_version, head_checkpoint_id, revision, '{}', 'drills of a newer release', \
  'a-newer-release', 'the checkpoint decides from now on', gen_random_uuid() \
FROM bank_balance_checkpoint_state";

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct PendingDay {
    day: String,
    outcome: String,
    attempts: i32,
    compared: bool,
}

impl Books {
    async fn activated_by_a_newer_release(&self) {
        self.sql(ACTIVATED_BY_A_NEWER_RELEASE).await;
    }

    async fn days(&self) -> Vec<PendingDay> {
        sqlx::query_as(
            "SELECT day::text, outcome, attempts, compared_at IS NOT NULL AS compared \
             FROM bank_balance_comparison ORDER BY day",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn a_day_a_newer_release_left_pending(&self) -> Vec<PendingDay> {
        self.sql(
            "INSERT INTO bank_balance_comparison (day, outcome, attempts) \
             VALUES ('2026-01-11', 'LEDGER_NOT_READ', 5)",
        )
        .await;
        self.days().await
    }
}

async fn compared_and_activated() -> Books {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
}

#[tokio::test]
async fn after_an_activation_a_comparison_completes_no_day_and_opens_no_difference() {
    let books = compared_and_activated().await;
    books.activated_by_a_newer_release().await;
    let before = books.days().await;
    books
        .booked_into_the_bank("top-up-2", "2026-01-10T20:00:00Z", 7)
        .await;
    books.banking.answer(
        "2026-01-10",
        reconciled("2026-01-11", 1000, [0, 0, 1000], [0, 0]),
    );

    books.compare().await;

    assert_eq!(books.days().await, before);
    assert!(books.differences("all").await.is_empty());
    assert_eq!(books.observations().await.len(), 1);
    assert_eq!(
        books.gauge("jaypay_bank_balance_superseded"),
        "jaypay_bank_balance_superseded 1.0"
    );
}

#[tokio::test]
async fn after_an_activation_the_writes_of_a_pending_day_leave_the_row_of_a_newer_release_as_it_is()
{
    let books = compared_and_activated().await;
    books.activated_by_a_newer_release().await;
    let before = books.a_day_a_newer_release_left_pending().await;

    books.banking.answer(
        "2026-01-10",
        json!({ "state": "NOT_RECONCILED", "day": "2026-01-11" }),
    );
    books.compare().await;
    books.banking.silent(true);
    books.compare().await;

    assert_eq!(books.days().await, before);
}

#[tokio::test]
async fn a_comparison_that_did_not_read_the_ledger_writes_nothing_once_an_activation_committed_meanwhile()
 {
    let books = compared_and_activated().await;
    let before = books.a_day_a_newer_release_left_pending().await;
    books.banking.answer(
        "2026-01-10",
        reconciled("2026-01-11", 1000, [0, 0, 1000], [0, 0]),
    );
    let hurried = Arc::new(Books::balances_reading_for(
        &books.database,
        &books.settings,
        &Metrics::default(),
        Duration::from_millis(300),
    ));
    let ledger = books.locked("ledger_line").await;
    let comparing = {
        let hurried = hurried.clone();
        tokio::spawn(async move { hurried.compare_due_days().await })
    };
    books.until_a_statement_waits_for("ledger_line").await;
    books.activated_by_a_newer_release().await;

    let compared = comparing.await.unwrap();
    drop(ledger);

    assert!(compared.is_err());
    assert_eq!(books.days().await, before);
}

#[tokio::test]
async fn a_verification_of_the_sums_that_takes_the_lock_after_an_activation_changes_nothing() {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    let eligibility = books.eligibility().await;
    let comparison = books.holding_the_lock_of_the_comparison().await;
    let balances = books.balances.clone();
    let verifying = tokio::spawn(async move { balances.verify_sums(VerifyWhen::Now).await });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    books.activated_by_a_newer_release().await;

    comparison.rollback().await.unwrap();

    assert_eq!(verifying.await.unwrap(), Ok(SumsRun::Superseded));
    assert!(books.verifications().await.is_empty());
    assert!(books.checkpoint_verifications().await.is_empty());
    assert_eq!(books.eligibility().await, eligibility);
}

#[tokio::test]
async fn a_failed_verification_of_the_sums_writes_nothing_once_an_activation_committed_meanwhile() {
    let books = Books::start().await;
    books.a_ledger_of_every_kind_compared_on_the_tenth().await;
    let eligibility = books.eligibility().await;
    let hurried = Arc::new(Books::balances_timed(
        &books.database,
        &books.settings,
        &Metrics::default(),
        BalanceTiming {
            verifies_the_sums_for_at_most: Duration::from_millis(300),
            ..BALANCE_TIMING
        },
    ));
    let ledger = books.locked("ledger_line").await;
    let verifying = {
        let hurried = hurried.clone();
        tokio::spawn(async move { hurried.verify_sums(VerifyWhen::Now).await })
    };
    books.until_a_statement_waits_for("ledger_line").await;
    books.activated_by_a_newer_release().await;

    let verified = verifying.await.unwrap();
    drop(ledger);

    assert_eq!(verified, Ok(SumsRun::Superseded));
    assert!(books.verifications().await.is_empty());
    assert_eq!(books.eligibility().await, eligibility);
}

#[tokio::test]
async fn a_failed_verification_of_the_checkpoint_writes_nothing_once_an_activation_committed_meanwhile()
 {
    let books = compared_and_activated().await;
    let eligibility = books.eligibility().await;
    let hurried = Arc::new(Books::balances_timed(
        &books.database,
        &books.settings,
        &Metrics::default(),
        BalanceTiming {
            verifies_the_sums_for_at_most: Duration::from_millis(300),
            ..BALANCE_TIMING
        },
    ));
    let checkpoints = books.locked("bank_balance_checkpoint").await;
    let verifying = {
        let hurried = hurried.clone();
        tokio::spawn(async move { hurried.verify_sums(VerifyWhen::Now).await })
    };
    books
        .until_a_statement_waits_for("bank_balance_checkpoint")
        .await;
    let comparison = books.holding_the_lock_of_the_comparison().await;
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    drop(checkpoints);
    books.activated_by_a_newer_release().await;
    comparison.rollback().await.unwrap();

    let verified = verifying.await.unwrap();

    assert_eq!(verified, Ok(SumsRun::Ended(SumsState::Verified)));
    assert!(books.checkpoint_verifications().await.is_empty());
    assert!(books.findings().await.is_empty());
    assert_eq!(books.eligibility().await, eligibility);
}

#[tokio::test]
async fn a_verification_of_the_checkpoint_that_waits_too_long_for_the_lock_writes_nothing_and_counts_it()
 {
    let books = compared_and_activated().await;
    let metrics = Metrics::default();
    let hurried = Arc::new(Books::balances_timed(
        &books.database,
        &books.settings,
        &metrics,
        BalanceTiming {
            a_verification_waits_for_a_comparison_for_at_most: Duration::from_millis(300),
            ..BALANCE_TIMING
        },
    ));
    let checkpoints = books.locked("bank_balance_checkpoint").await;
    let verifying = {
        let hurried = hurried.clone();
        tokio::spawn(async move { hurried.verify_sums(VerifyWhen::Now).await })
    };
    books
        .until_a_statement_waits_for("bank_balance_checkpoint")
        .await;
    let mut activation = books.holding_the_lock_of_the_comparison().await;
    drop(checkpoints);

    let first = verifying.await.unwrap();
    let counted = metrics.encode();
    sqlx::query(ACTIVATED_BY_A_NEWER_RELEASE)
        .execute(&mut *activation)
        .await
        .unwrap();
    activation.commit().await.unwrap();
    let next = hurried.verify_sums(VerifyWhen::Now.after(&first)).await;

    assert_eq!(first, Ok(SumsRun::Ended(SumsState::Verified)));
    assert_eq!(next, Ok(SumsRun::NotDue));
    assert!(books.checkpoint_verifications().await.is_empty());
    assert!(
        counted
            .lines()
            .any(|line| line == "jaypay_bank_balance_checkpoint_verifications_not_recorded_total 1"),
        "{counted}"
    );
    assert!(
        metrics
            .encode()
            .lines()
            .any(|line| line == "jaypay_bank_balance_checkpoint_verifications_not_recorded_total 1")
    );
}

impl Books {
    fn workers_started_with(&self, compares_bank_balances: bool) -> Metrics {
        let metrics = Metrics::default();
        let settings = Settings {
            compares_bank_balances,
            ..self.settings.clone()
        };
        let gauges = BankBalanceGauges::new(&metrics);
        let balances = Arc::new(
            bank_balances(
                self.database.clone(),
                &settings,
                gauges.clone(),
                metrics.clone(),
                BALANCE_TIMING,
            )
            .unwrap(),
        );
        start_bank_balance_workers(&Workers::new(&metrics), &balances, &gauges, &settings);
        metrics
    }

    async fn until_a_day_is_compared(&self) {
        tokio::time::timeout(TEST_TIMEOUT, async {
            while self.days().await.iter().all(|day| !day.compared) {
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
    }
}

fn started(metrics: &Metrics) -> Vec<String> {
    metrics
        .encode()
        .lines()
        .filter(|line| {
            line.starts_with("jaypay_worker_panics_total{")
                || line.starts_with("jaypay_bank_balance_comparison_enabled ")
        })
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn an_instance_told_not_to_compare_starts_neither_the_comparison_the_verification_the_revision_the_repair_nor_the_recount_and_says_so()
 {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 1000, [0, 0, 1000], [0, 0]));

    let off = books.workers_started_with(false);
    sleep(Duration::from_millis(500)).await;

    assert_eq!(
        started(&off),
        ["jaypay_bank_balance_comparison_enabled 0.0"]
    );
    assert!(books.days().await.is_empty());

    let on = books.workers_started_with(true);
    books.until_a_day_is_compared().await;

    assert_eq!(
        started(&on),
        [
            "jaypay_worker_panics_total{worker=\"compare-bank-balance\"} 0",
            "jaypay_worker_panics_total{worker=\"verify-bank-balance-sums\"} 0",
            "jaypay_worker_panics_total{worker=\"revise-bank-balance\"} 0",
            "jaypay_worker_panics_total{worker=\"repair-bank-balance-checkpoint\"} 0",
            "jaypay_worker_panics_total{worker=\"recount-bank-balance\"} 0",
            "jaypay_bank_balance_comparison_enabled 1.0",
        ]
    );
}

impl Books {
    fn last_compared_seconds(&self) -> f64 {
        self.gauge("jaypay_bank_balance_last_compared_seconds ")
            .rsplit(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    }
}

#[tokio::test]
async fn the_age_of_the_last_comparison_runs_from_the_first_attempt_until_a_day_is_compared() {
    let books = Books::start().await;
    books.compare().await;
    assert!(books.last_compared_seconds() < 60.0);

    books
        .sql(
            "INSERT INTO bank_balance_comparison (day, outcome, attempts, first_tried_at) \
             VALUES ('2026-01-10', 'STATEMENT_NOT_RECONCILED', 9, now() - interval '3 days')",
        )
        .await;
    books.compare().await;
    let pending = books.last_compared_seconds();
    assert!(
        (259_200.0..259_200.0 + 600.0).contains(&pending),
        "{pending}"
    );

    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    let since_the_cut_off: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM now() - cut_off)::float8 FROM bank_balance_comparison \
         WHERE day = '2026-01-10'",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    let compared = books.last_compared_seconds();
    assert!(
        (since_the_cut_off - 600.0..=since_the_cut_off).contains(&compared),
        "{compared} {since_the_cut_off}"
    );
}

#[tokio::test]
async fn the_age_of_the_last_comparison_keeps_growing_while_nothing_counts_it_again() {
    let books = Books::start().await;
    books
        .sql(
            "INSERT INTO bank_balance_comparison (day, outcome, attempts, first_tried_at) \
             VALUES ('2026-01-10', 'STATEMENT_NOT_RECONCILED', 9, now() - interval '3 days')",
        )
        .await;
    books.compare().await;
    let counted = books.last_compared_seconds();

    sleep(Duration::from_millis(1100)).await;

    let scraped = books.last_compared_seconds();
    assert!(scraped >= counted + 1.0, "{counted} {scraped}");
}

#[tokio::test]
async fn while_no_day_was_tried_the_age_runs_from_the_last_count() {
    let books = Books::start().await;
    books.compare().await;
    let counted = books.last_compared_seconds();

    sleep(Duration::from_millis(1100)).await;

    let scraped = books.last_compared_seconds();
    assert!(counted < 60.0, "{counted}");
    assert!(
        (counted + 1.0..60.0).contains(&scraped),
        "{counted} {scraped}"
    );
}

fn bound(day: &Value) -> (Value, Value, Value, Value) {
    (
        day["day"].clone(),
        day["completionMode"].clone(),
        day["evidence"].clone(),
        day["revisable"].clone(),
    )
}

#[tokio::test]
async fn the_list_of_days_shows_the_original_each_day_is_bound_to() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books.checkpoint_stopped().await;
    books.compared_on("2026-01-10", "2026-01-11", 1000).await;
    books.banking.answer(
        "2026-01-11",
        json!({ "state": "NOT_RECONCILED", "day": "2026-01-12" }),
    );
    books.compare().await;

    let days: Vec<_> = books.comparisons().await.iter().map(bound).collect();

    assert_eq!(
        days,
        [
            (json!("2026-01-12"), Value::Null, Value::Null, json!(false)),
            (
                json!("2026-01-11"),
                json!("LEGACY_WITH_SHADOW"),
                json!("NOT_COMPARABLE"),
                json!(true)
            ),
            (
                json!("2026-01-10"),
                json!("LEGACY_WITH_SHADOW"),
                json!("BOTH_MATCH"),
                json!(true)
            ),
        ]
    );
}

#[tokio::test]
async fn a_day_completed_before_the_fence_is_marked_so_and_shows_no_original() {
    let books = Books::start_with_a_day_written_before_the_fence(
        "INSERT INTO bank_balance_comparison (day, outcome, attempts, cut_off, statement_revision, \
           ledger_balance, bank_balance, unexplained, compared_at, summed_until, openings_summed, \
           remittances_summed, payouts_summed, other_summed, recharges_held_summed) \
         VALUES ('2026-01-08', 'AGREES', 1, '2026-01-08 15:00:00+00', 1, 0, 0, 0, now(), \
           '2026-01-07 15:00:00+00', 0, 0, 0, 0, 0)",
    )
    .await;

    let days: Vec<_> = books.comparisons().await.iter().map(bound).collect();

    assert_eq!(
        days,
        [(
            json!("2026-01-08"),
            json!("BEFORE_THE_FENCE"),
            Value::Null,
            json!(false)
        )]
    );
}

#[tokio::test]
async fn the_gauges_of_the_shadow_read_only_the_original_each_day_is_bound_to() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-07T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .sql(
            "INSERT INTO bank_balance_observation (day, mode, cut_off, algorithm_version, compared, \
               payouts_not_confirmed, remittances_not_sent, remittances_not_confirmed, \
               top_ups_not_credited, evidence, failure, observed_at) \
             SELECT day, 'LEGACY_WITH_SHADOW', cut_off, 1, '{0,0,0,0,0}', 0, 0, 0, 0, \
               'NOT_COMPARABLE', 'written later and bound to no day', now() \
             FROM bank_balance_comparison WHERE day = '2026-01-10'; \
             INSERT INTO bank_balance_observation (day, mode, chain, observed_watermark, cut_off, \
               algorithm_version, compared, new_total, tail, reference, payouts_not_confirmed, \
               remittances_not_sent, remittances_not_confirmed, top_ups_not_credited, evidence, \
               observed_at) \
             VALUES ('2026-01-08', 'LEGACY_WITH_SHADOW', 'ROOT', '700'::xid8, \
               '2026-01-08 15:00:00+00', 1, '{0,0,0,0,0}', '{0,0,0,0,0,0,0}', '{0,0,0,0,0,0,0}', \
               '{0,0,0,0,0,0,0}', 0, 0, 0, 0, 'BOTH_MATCH', now())",
        )
        .await;

    books.compare().await;

    assert!(
        books.gauge_line("jaypay_bank_balance_shadow_days{evidence=\"BOTH_MATCH\"} 1.0"),
        "{}",
        books.metrics.encode()
    );
    assert!(books.gauge_line("jaypay_bank_balance_shadow_days{evidence=\"NOT_COMPARABLE\"} 0.0"));
    assert!(books.gauge_line("jaypay_bank_balance_shadow_failed_days 0.0"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_starts_while_the_fence_commits_completes_the_day_once_with_its_evidence() {
    let books = Books::start_before_the_fence().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books
        .banking
        .answer("", reconciled("2026-01-10", 1000, [0, 0, 1000], [0, 0]));
    let migrator = books._postgres.migrator().await;
    let mut reader = books.owner.pool().begin().await.unwrap();
    sqlx::query("SET LOCAL lock_timeout = 0")
        .execute(&mut *reader)
        .await
        .unwrap();
    sqlx::query("SELECT count(*) FROM bank_balance_observation")
        .execute(&mut *reader)
        .await
        .unwrap();
    let waiting = async {
        books
            .until_a_statement_waits_for("bank_balance_observation")
            .await;
        let while_the_fence_waits = books.balances.compare_due_days().await;
        reader.commit().await.unwrap();
        while_the_fence_waits
    };

    let (fenced, while_the_fence_waits) =
        tokio::join!(money_service::adapter::schema::migrate(&migrator), waiting);
    fenced.unwrap();
    books.compare().await;
    books.compare().await;

    assert!(while_the_fence_waits.is_err());
    let completed: Vec<(String, Option<String>, i64)> = sqlx::query_as(
        "SELECT comparison.day::text, comparison.completion_mode, \
           (SELECT count(*) FROM bank_balance_observation seen WHERE seen.day = comparison.day) \
         FROM bank_balance_comparison comparison WHERE compared_at IS NOT NULL",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        completed,
        [(
            "2026-01-10".to_owned(),
            Some("LEGACY_WITH_SHADOW".to_owned()),
            1
        )]
    );
}

#[derive(Debug, sqlx::FromRow)]
struct Repair {
    state: String,
    scope: Option<String>,
    scope_reason: Option<String>,
    earliest_invalid_checkpoint_id: Option<i64>,
    superseded_why: Option<String>,
}

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
struct RepairRead {
    ordinal: i32,
    vector: Option<Vec<i64>>,
    lines_unseen: Option<i64>,
    complete: bool,
}

impl Books {
    async fn repair(&self) -> RepairRun {
        self.balances.repair().await.unwrap()
    }

    async fn checkpoint_answer(&self) -> Value {
        let (status, body) = self.get("/ledger/bank-balance/checkpoint").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn repairs(&self) -> Vec<Repair> {
        sqlx::query_as(
            "SELECT state, scope, scope_reason, earliest_invalid_checkpoint_id, superseded_why \
             FROM bank_balance_checkpoint_repair ORDER BY repair_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn repair_reads(&self) -> Vec<RepairRead> {
        sqlx::query_as(
            "SELECT ordinal, vector, lines_unseen, complete FROM bank_balance_checkpoint_repair_read \
             ORDER BY read_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn candidate(&self) -> Option<(Vec<i64>, i64)> {
        sqlx::query_as("SELECT vector, pending_revision FROM bank_balance_checkpoint_candidate")
            .fetch_optional(self.database.pool())
            .await
            .unwrap()
    }

    async fn state_revision(&self) -> i64 {
        sqlx::query_scalar("SELECT revision FROM bank_balance_checkpoint_state")
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn checkpoint_ids(&self) -> Vec<i64> {
        sqlx::query_scalar(
            "SELECT checkpoint_id FROM bank_balance_checkpoint ORDER BY checkpoint_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn chain_of_three_days(&self) -> Vec<i64> {
        self.booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
            .await;
        self.compared_on("", "2026-01-10", 1000).await;
        self.booked_into_the_bank("top-up-2", "2026-01-10T10:00:00Z", 200)
            .await;
        self.compared_on("2026-01-10", "2026-01-11", 1200).await;
        self.booked_into_the_bank("top-up-3", "2026-01-11T10:00:00Z", 30)
            .await;
        self.compared_on("2026-01-11", "2026-01-12", 1230).await;
        self.checkpoint_ids().await
    }

    async fn quarantined_by(&self, corruption: &str) {
        self.sql(corruption).await;
        self.verify().await;
        assert_eq!(self.eligibility().await, "SUM_MISMATCH");
    }

    async fn finding_opened(&self) -> i64 {
        self.sql(
            "INSERT INTO bank_balance_integrity_finding (line_id, entry_key, account_type, amount, \
               line_posting_xid, entry_posting_xid, found_by) \
             SELECT line.line_id, line.entry_key, line.account_type, line.amount, NULL, \
               entry.posting_xid, 'STEP' \
             FROM ledger_line line JOIN ledger_entry entry USING (entry_key) \
             ORDER BY line.line_id LIMIT 1",
        )
        .await;
        sqlx::query_scalar("SELECT max(finding_id) FROM bank_balance_integrity_finding")
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn finding_accepted(&self, finding_id: i64) {
        let request = Uuid::now_v7();
        self.sql(&format!(
            "INSERT INTO bank_balance_checkpoint_request (request_id, staff, action, target, \
               state_revision, reason, digest_version, body_digest, answer) \
             VALUES ('{request}', '{STAFF}', 'RECORD_FINDING_EVENTS', '{finding_id}', 0, 'checked', 1, \
               'digest', '{{}}'); \
             INSERT INTO bank_balance_integrity_event_batch (request_id, event, explanation, staff, reason) \
             VALUES ('{request}', 'ACCEPTED_AS_POSTED', 'posted on purpose', '{STAFF}', 'checked'); \
             INSERT INTO bank_balance_integrity_event (batch_id, finding_id, closes) \
             SELECT max(batch_id), {finding_id}, true FROM bank_balance_integrity_event_batch"
        ))
        .await;
    }
}

#[tokio::test]
async fn a_repair_names_the_earliest_wrong_step_and_two_equal_reads_confirm_a_candidate() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id >= {}",
            chain[1]
        ))
        .await;
    let ledger_now = books.checkpoints().await[2].summed.clone();

    let located = books.repair().await;
    let confirmed = books.repair().await;

    assert_eq!(located, RepairRun::Located(Scope::FromStep(chain[1])));
    assert_eq!(confirmed, RepairRun::Confirmed);
    let repairs = books.repairs().await;
    assert_eq!(repairs.len(), 1, "{repairs:?}");
    assert_eq!(repairs[0].state, "CONFIRMED");
    assert_eq!(repairs[0].scope.as_deref(), Some("FROM_STEP"));
    assert_eq!(repairs[0].earliest_invalid_checkpoint_id, Some(chain[1]));
    let reads = books.repair_reads().await;
    assert_eq!(reads.len(), 2, "{reads:?}");
    assert!(reads.iter().all(|read| read.complete));
    let mut counted = ledger_now;
    counted[3] -= 5;
    assert_eq!(reads[0].vector.as_deref(), Some(counted.as_slice()));
    assert_eq!(
        books.candidate().await,
        Some((counted.clone(), books.state_revision().await))
    );
    assert_eq!(books.eligibility().await, "REBUILD_PENDING");
    assert_eq!(books.head().await, Some(chain[2]));
    assert!(
        books.gauge_line("jaypay_bank_balance_checkpoint_fact{fact=\"CANDIDATE_CONFIRMED\"} 1.0")
    );
    assert!(
        books.gauge_line("jaypay_bank_balance_checkpoint_repair_state{state=\"CONFIRMED\"} 1.0")
    );
    let answer = books.checkpoint_answer().await;
    assert_eq!(answer["eligibility"], "REBUILD_PENDING", "{answer}");
    assert_eq!(answer["trusted"], false);
    assert_eq!(
        answer["blockers"],
        serde_json::json!(["CANDIDATE_WAITS_FOR_APPROVAL", "HEAD_NOT_VERIFIED"])
    );
    assert_eq!(answer["facts"]["quarantinedFromCheckpointId"], chain[2]);
    assert_eq!(answer["head"]["checkpointId"], chain[2]);
    assert_eq!(answer["repair"]["state"], "CONFIRMED");
    assert_eq!(answer["repair"]["scope"], "FROM_STEP");
    assert_eq!(answer["repair"]["earliestInvalidCheckpointId"], chain[1]);
    assert_eq!(answer["repair"]["reads"].as_array().unwrap().len(), 2);
    assert_eq!(answer["repair"]["candidate"]["summed"]["other"], counted[3]);
    assert_eq!(books.repair().await, RepairRun::Confirmed);
    assert_eq!(books.repair_reads().await.len(), 2);
}

#[tokio::test]
async fn a_wrong_root_is_the_earliest_step_though_every_increment_after_it_adds_up() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[2] = summed[2] - 7")
        .await;

    assert_eq!(
        books.repair().await,
        RepairRun::Located(Scope::FromStep(chain[0]))
    );
}

#[tokio::test]
async fn a_step_whose_boundary_goes_back_breaks_the_lineage_and_the_scope_is_the_root() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET cut_off = cut_off - interval '3 days' \
             WHERE checkpoint_id = {middle}; \
             UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 1 WHERE checkpoint_id = {head}",
            middle = chain[1],
            head = chain[2]
        ))
        .await;

    books.repair().await;

    let repairs = books.repairs().await;
    assert_eq!(repairs[0].scope.as_deref(), Some("ROOT"), "{repairs:?}");
    assert_eq!(repairs[0].scope_reason.as_deref(), Some("LINEAGE_BROKEN"));
    assert_eq!(repairs[0].earliest_invalid_checkpoint_id, None);
}

#[tokio::test]
async fn a_head_that_names_a_root_its_steps_do_not_lead_to_breaks_the_lineage() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET built_on_checkpoint_id = NULL, root_checkpoint_id = NULL, \
               closed_since = NULL, dated_since = NULL, summed[4] = summed[4] + 3, \
               origin = (SELECT origin FROM bank_balance_checkpoint WHERE checkpoint_id = {root}) \
             WHERE checkpoint_id = {middle}; \
             UPDATE bank_balance_checkpoint SET built_on_checkpoint_id = {root}, \
               root_checkpoint_id = {middle}, summed[4] = summed[4] + 1 WHERE checkpoint_id = {head}",
            root = chain[0],
            middle = chain[1],
            head = chain[2]
        ))
        .await;

    books.repair().await;

    let repairs = books.repairs().await;
    assert_eq!(repairs[0].scope.as_deref(), Some("ROOT"), "{repairs:?}");
    assert_eq!(repairs[0].scope_reason.as_deref(), Some("LINEAGE_BROKEN"));
    assert_eq!(repairs[0].earliest_invalid_checkpoint_id, None);
}

#[tokio::test]
async fn a_chain_kept_under_another_generation_than_the_state_breaks_the_lineage_once() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by(
            "INSERT INTO bank_balance_generation (incarnation) VALUES (gen_random_uuid()); \
             UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 1, \
               generation_id = (SELECT max(generation_id) FROM bank_balance_generation)",
        )
        .await;

    books.repair().await;
    books.repair().await;

    let repairs = books.repairs().await;
    assert_eq!(repairs.len(), 1, "{repairs:?}");
    assert_eq!(repairs[0].scope.as_deref(), Some("ROOT"), "{repairs:?}");
    assert_eq!(repairs[0].scope_reason.as_deref(), Some("LINEAGE_BROKEN"));
    let bound: bool = sqlx::query_scalar(
        "SELECT run.generation_id = state.generation_id FROM bank_balance_checkpoint_repair run, \
         bank_balance_checkpoint_state state",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert!(bound);
}

#[tokio::test]
async fn a_chain_of_another_algorithm_is_repaired_from_its_root_under_the_current_one() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    books.compared_on("", "2026-01-10", 1000).await;
    books
        .quarantined_by(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5, algorithm_version = 2",
        )
        .await;

    books.repair().await;

    let repairs = books.repairs().await;
    assert_eq!(repairs[0].scope.as_deref(), Some("ROOT"), "{repairs:?}");
    assert_eq!(repairs[0].scope_reason.as_deref(), Some("LINEAGE_BROKEN"));
    let version: i32 =
        sqlx::query_scalar("SELECT algorithm_version FROM bank_balance_checkpoint_repair")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    assert_eq!(version, 1);
}

#[tokio::test]
async fn a_head_of_another_generation_past_the_steps_one_run_walks_breaks_the_lineage() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .sql(&format!(
            "DO $$ DECLARE below bigint := {head}; BEGIN \
               FOR step IN 1..200 LOOP \
                 INSERT INTO bank_balance_checkpoint (root_checkpoint_id, built_on_checkpoint_id, \
                   origin, watermark, cut_off, generation_id, algorithm_version, summed, \
                   closed_since, dated_since, read_at) \
                 SELECT root_checkpoint_id, below, 'INCREMENT', watermark, cut_off, generation_id, \
                   algorithm_version, summed, '{{0,0,0,0,0,0,0}}', '{{0,0,0,0,0,0,0}}', read_at \
                 FROM bank_balance_checkpoint WHERE checkpoint_id = below \
                 RETURNING checkpoint_id INTO below; \
               END LOOP; \
               UPDATE bank_balance_checkpoint_state SET head_checkpoint_id = below, \
                 revision = revision + 1; \
             END $$; \
             INSERT INTO bank_balance_generation (incarnation) VALUES (gen_random_uuid()); \
             UPDATE bank_balance_checkpoint SET \
               generation_id = (SELECT max(generation_id) FROM bank_balance_generation) \
             WHERE checkpoint_id = (SELECT head_checkpoint_id FROM bank_balance_checkpoint_state)",
            head = chain[2]
        ))
        .await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id <> {}",
            chain[0]
        ))
        .await;

    for _ in 0..3 {
        books.repair().await;
    }

    let repairs = books.repairs().await;
    assert_eq!(repairs[0].scope.as_deref(), Some("ROOT"), "{repairs:?}");
    assert_eq!(repairs[0].scope_reason.as_deref(), Some("LINEAGE_BROKEN"));
}

#[tokio::test]
async fn sums_of_the_ledger_past_the_range_of_a_bigint_widen_the_repair_to_the_root_as_an_overflow()
{
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books
        .sql(
            "INSERT INTO ledger_entry (entry_key, recorded_at, posting_xid) \
             SELECT 'huge', recorded_at, posting_xid FROM ledger_entry WHERE entry_key = 'top-up-1'; \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, posting_xid) \
             SELECT 'huge', account_type, account_owner, amount, \
               (SELECT posting_xid FROM ledger_entry WHERE entry_key = 'top-up-1') \
             FROM (VALUES ('BANK', '', 9000000000000000000), ('BANK', '', 9000000000000000000), \
               ('WALLET', '7', -9000000000000000000), ('WALLET', '7', -9000000000000000000)) \
               lines (account_type, account_owner, amount)",
        )
        .await;

    books.repair().await;

    let repairs = books.repairs().await;
    assert_eq!(repairs[0].scope.as_deref(), Some("ROOT"), "{repairs:?}");
    assert_eq!(repairs[0].scope_reason.as_deref(), Some("SUMS_OVERFLOW"));
}

#[tokio::test]
async fn a_writer_replaced_while_a_step_is_recounted_keeps_no_progress_of_the_walk_and_stops_the_history()
 {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .sql(&format!(
            "DO $$ DECLARE below bigint := {head}; BEGIN \
               FOR step IN 1..200 LOOP \
                 INSERT INTO bank_balance_checkpoint (root_checkpoint_id, built_on_checkpoint_id, \
                   origin, watermark, cut_off, generation_id, algorithm_version, summed, \
                   closed_since, dated_since, read_at) \
                 SELECT root_checkpoint_id, below, 'INCREMENT', watermark, cut_off, generation_id, \
                   algorithm_version, summed, '{{0,0,0,0,0,0,0}}', '{{0,0,0,0,0,0,0}}', read_at \
                 FROM bank_balance_checkpoint WHERE checkpoint_id = below \
                 RETURNING checkpoint_id INTO below; \
               END LOOP; \
               UPDATE bank_balance_checkpoint_state SET head_checkpoint_id = below, \
                 revision = revision + 1; \
             END $$",
            head = chain[2]
        ))
        .await;
    books
        .quarantined_by(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 \
             WHERE checkpoint_id = (SELECT head_checkpoint_id FROM bank_balance_checkpoint_state)",
        )
        .await;
    assert_eq!(books.repair().await, RepairRun::Locating);
    let cursor = "SELECT cursor_checkpoint_id FROM bank_balance_checkpoint_repair";
    let walked: Option<i64> = sqlx::query_scalar(cursor)
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    let holder = books.locked("ledger_line").await;
    let balances = books.balances.clone();
    let repairing = tokio::spawn(async move { balances.repair().await });
    books.until_a_statement_waits_for("ledger_line").await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;
    holder.rollback().await.unwrap();

    assert_eq!(repairing.await.unwrap().unwrap(), RepairRun::Stopped);
    let after: Option<i64> = sqlx::query_scalar(cursor)
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    assert_eq!(after, walked);
    assert_eq!(books.eligibility().await, "GENERATION_UNKNOWN");
}

#[tokio::test]
async fn a_writer_that_changes_while_a_finding_holds_the_repair_stops_the_history() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    books.finding_opened().await;
    books.verify().await;
    assert_eq!(books.eligibility().await, "INTEGRITY_FINDING");
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;

    assert_eq!(books.repair().await, RepairRun::Stopped);

    assert_eq!(books.eligibility().await, "GENERATION_UNKNOWN");
}

#[tokio::test]
async fn a_finding_that_opens_over_a_quarantine_holds_the_repair_and_when_it_closes_the_repair_goes_on()
 {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    let finding = books.finding_opened().await;
    books.verify().await;

    assert_eq!(books.eligibility().await, "INTEGRITY_FINDING");
    let held = books.checkpoint_answer().await;
    assert_eq!(held["findings"][0]["findingId"], finding, "{held}");
    assert_eq!(held["findings"][0]["settled"], false);
    assert_eq!(held["facts"]["findingsUnsettled"], 1);
    assert!(
        held["blockers"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("FINDINGS_UNSETTLED"))
    );
    assert!(books.gauge_line("jaypay_bank_balance_integrity_findings 1.0"));
    assert_eq!(books.repair().await, RepairRun::NothingToRepair);
    let superseded = books.repairs().await;
    assert_eq!(superseded[0].state, "SUPERSEDED", "{superseded:?}");
    assert_eq!(
        superseded[0].superseded_why.as_deref(),
        Some("VERIFICATION")
    );
    books.compared_on("2026-01-12", "2026-01-13", 1230).await;
    assert_eq!(books.head().await, Some(chain[2]));

    books.finding_accepted(finding).await;
    books.verify().await;

    let settled = books.checkpoint_answer().await;
    assert_eq!(settled["findings"][0]["settled"], true, "{settled}");
    assert_eq!(
        settled["findings"][0]["events"][0]["event"],
        "ACCEPTED_AS_POSTED"
    );
    assert_eq!(settled["facts"]["findingsUnsettled"], 0);
    assert_eq!(books.eligibility().await, "SUM_MISMATCH");
    assert_eq!(books.quarantined_from().await, Some(chain[2]));
    assert_eq!(
        books.repair().await,
        RepairRun::Located(Scope::FromStep(chain[0]))
    );
    assert_eq!(books.repair().await, RepairRun::Confirmed);
    assert_eq!(books.eligibility().await, "REBUILD_PENDING");
    assert_eq!(books.checkpoint_ids().await, chain);
}

#[tokio::test]
async fn a_finding_that_opens_and_closes_over_a_stopped_history_leaves_it_stopped() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books.checkpoint_stopped().await;
    let finding = books.finding_opened().await;
    books.verify().await;
    assert_eq!(books.eligibility().await, "WATERMARK_REGRESSED");

    books.finding_accepted(finding).await;
    books.compared_on("2026-01-12", "2026-01-13", 1230).await;
    books.verify().await;

    assert_eq!(books.eligibility().await, "WATERMARK_REGRESSED");
    assert_eq!(books.repair().await, RepairRun::NothingToRepair);
}

#[tokio::test]
async fn a_second_mismatch_at_the_same_boundary_leaves_the_candidate_and_its_revision() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    books.repair().await;
    let pending = books.state_revision().await;

    books.verify().await;

    assert_eq!(books.state_revision().await, pending);
    assert_eq!(books.eligibility().await, "REBUILD_PENDING");
    assert_eq!(
        books.candidate().await.map(|(_, revision)| revision),
        Some(pending)
    );
    assert_eq!(books.repairs().await[0].state, "CONFIRMED");
}

#[tokio::test]
async fn a_repair_that_stopped_after_its_last_step_and_before_its_scope_locates_again() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books
        .sql("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] - 5")
        .await;
    assert_eq!(
        books.repair().await,
        RepairRun::Located(Scope::Root(Broken::NothingFound))
    );
    books
        .sql(
            "UPDATE bank_balance_checkpoint_repair SET scope = NULL, scope_reason = NULL, \
               earliest_invalid_checkpoint_id = NULL",
        )
        .await;

    assert_eq!(
        books.repair().await,
        RepairRun::Located(Scope::Root(Broken::NothingFound))
    );
    assert_eq!(books.repair().await, RepairRun::Confirmed);
    let repairs = books.repairs().await;
    assert_eq!(repairs[0].scope.as_deref(), Some("ROOT"), "{repairs:?}");
    assert_eq!(books.head().await, Some(chain[2]));
}

#[tokio::test]
async fn an_incomplete_read_or_a_failure_is_no_progress_of_the_repair() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 1), ("WALLET", "7", -1)])
        .await;
    assert_eq!(books.repair().await, RepairRun::Reading);
    books
        .sql(
            "UPDATE bank_balance_checkpoint_repair SET progressed_at = now() - interval '2 hours', \
               last_failure = 'TIMED_OUT'",
        )
        .await;

    assert_eq!(books.repair().await, RepairRun::Reading);

    let without_progress: f64 = books
        .gauge("jaypay_bank_balance_checkpoint_repair_without_progress_seconds")
        .rsplit(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(without_progress >= 7200.0, "{without_progress}");
}

#[tokio::test]
async fn a_first_read_that_is_incomplete_after_the_scope_is_located_is_no_progress_of_the_repair() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    assert!(matches!(books.repair().await, RepairRun::Located(_)));
    assert_eq!(books.repairs().await[0].state, "LOCATING");
    books
        .sql("UPDATE bank_balance_checkpoint_repair SET progressed_at = now() - interval '2 hours'")
        .await;
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 1), ("WALLET", "7", -1)])
        .await;

    assert_eq!(books.repair().await, RepairRun::Reading);

    let without_progress: f64 = books
        .gauge("jaypay_bank_balance_checkpoint_repair_without_progress_seconds")
        .rsplit(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(without_progress >= 7200.0, "{without_progress}");
}

#[tokio::test]
async fn the_lines_a_read_of_the_repair_saw_without_a_finding_are_counted_as_unseen() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 1), ("WALLET", "7", -1)])
        .await;

    assert_eq!(books.repair().await, RepairRun::Reading);

    assert!(
        books
            .gauge("jaypay_bank_balance_lines_unseen")
            .ends_with(" 2.0"),
        "{}",
        books.gauge("jaypay_bank_balance_lines_unseen")
    );
}

#[tokio::test]
async fn an_unseen_line_makes_a_read_incomplete_and_it_is_read_again_without_a_disagreement() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 1), ("WALLET", "7", -1)])
        .await;

    assert_eq!(books.repair().await, RepairRun::Reading);

    let reads = books.repair_reads().await;
    assert!(reads.len() > 1, "{reads:?}");
    assert!(
        reads
            .iter()
            .all(|read| !read.complete && read.lines_unseen == Some(2))
    );
    assert_eq!(books.repairs().await[0].state, "READING");
    assert_eq!(books.eligibility().await, "SUM_MISMATCH");
}

#[tokio::test]
async fn two_complete_reads_that_differ_keep_both_and_open_an_incident() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    books
        .sql(
            "INSERT INTO bank_balance_checkpoint_repair_read (repair_id, ordinal, watermark, cut_off, \
               vector, snapshot_xmin, lines_not_of_their_entry, lines_unseen, findings_unsettled, \
               scan_finished, complete, read_at) \
             SELECT repair_id, 1, watermark, cut_off, '{1,1,1,1,1,1,1}', watermark, 0, 0, 0, true, \
               true, now() \
             FROM bank_balance_checkpoint_repair",
        )
        .await;

    assert_eq!(books.repair().await, RepairRun::ReadsDiffer);

    assert_eq!(books.repair_reads().await.len(), 2);
    assert_eq!(books.repairs().await[0].state, "READS_DIFFER");
    assert_eq!(books.candidate().await, None);
    assert_eq!(books.eligibility().await, "INTEGRITY_FINDING");
    assert!(books.gauge_line("jaypay_bank_balance_checkpoint_fact{fact=\"READS_DIFFER\"} 1.0"));
    assert_eq!(books.repair().await, RepairRun::NothingToRepair);
}

#[tokio::test]
async fn a_writer_that_names_no_incarnation_after_a_confirmed_candidate_stops_the_history() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    assert_eq!(books.repair().await, RepairRun::Confirmed);
    books.sql("DELETE FROM payout_control").await;

    assert_eq!(books.repair().await, RepairRun::Stopped);

    assert_eq!(books.eligibility().await, "GENERATION_UNKNOWN");
    assert_eq!(books.repairs().await[0].state, "SUPERSEDED");
}

#[tokio::test]
async fn a_writer_that_changes_while_the_head_is_frozen_stops_the_history_and_supersedes_the_repair()
 {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;

    assert_eq!(books.repair().await, RepairRun::Stopped);

    assert_eq!(books.eligibility().await, "GENERATION_UNKNOWN");
    let repairs = books.repairs().await;
    assert_eq!(repairs[0].state, "SUPERSEDED", "{repairs:?}");
    assert_eq!(repairs[0].superseded_why.as_deref(), Some("REPAIR"));
    assert_eq!(books.repair().await, RepairRun::NothingToRepair);
}

#[tokio::test]
async fn the_checkpoint_is_not_answered_with_findings_it_could_not_count() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    let mut holding = books.owner.pool().begin().await.unwrap();
    sqlx::query("LOCK TABLE bank_balance_integrity_finding IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *holding)
        .await
        .unwrap();
    let client = books.client.clone();
    let url = format!("{}/ledger/bank-balance/checkpoint", books.service);
    let reading = tokio::spawn(async move {
        client
            .get(url)
            .header("x-jaypay-staff", STAFF)
            .send()
            .await
            .unwrap()
            .status()
    });
    books
        .until_a_statement_waits_for("bank_balance_integrity_finding")
        .await;
    for _ in 0..4000 {
        let page_waits: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_stat_activity \
             WHERE wait_event_type = 'Lock' AND query LIKE 'SELECT finding_id, line_id%')",
        )
        .fetch_one(books.database.pool())
        .await
        .unwrap();
        if page_waits || reading.is_finished() {
            break;
        }
        sleep(Duration::from_millis(5)).await;
    }
    holding.commit().await.unwrap();

    let status = reading.await.unwrap();

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn a_confirmed_repair_superseded_at_its_start_leaves_the_state_without_its_candidate() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    for _ in 0..5 {
        if books.eligibility().await == "REBUILD_PENDING" {
            break;
        }
        books.repair().await;
    }
    assert_eq!(books.eligibility().await, "REBUILD_PENDING");
    books
        .sql("UPDATE bank_balance_checkpoint_state SET revision = revision + 1")
        .await;
    let mut holding = books.owner.pool().begin().await.unwrap();
    sqlx::query("LOCK TABLE ledger_line IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *holding)
        .await
        .unwrap();

    let _ = books.balances.repair().await;
    holding.rollback().await.unwrap();

    let repairs = books.repairs().await;
    assert_eq!(repairs[0].state, "SUPERSEDED", "{repairs:?}");
    assert_eq!(books.eligibility().await, "SUM_MISMATCH");
    let bound: bool = sqlx::query_scalar(
        "SELECT run.bound_at_revision = state.revision FROM bank_balance_checkpoint_repair run, \
         bank_balance_checkpoint_state state WHERE run.ended_at IS NULL",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert!(bound);
}

#[tokio::test]
async fn a_quarantine_with_lines_unseen_cannot_stand_as_a_mismatch() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;

    let refused = books
        .sql_fails("UPDATE bank_balance_checkpoint_state SET lines_unseen = 1")
        .await;

    assert!(
        refused.contains("bank_balance_checkpoint_state_eligibility_follows_its_facts"),
        "{refused}"
    );
}

#[tokio::test]
async fn a_writer_restored_before_the_repair_takes_the_lock_stops_nothing() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    let incarnation: String = sqlx::query_scalar("SELECT incarnation::text FROM payout_control")
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    let lock = "SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'))";
    let mut first = books.owner.pool().begin().await.unwrap();
    sqlx::query(lock).execute(&mut *first).await.unwrap();
    let balances = books.balances.clone();
    let repairing = tokio::spawn(async move { balances.repair().await });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;
    books
        .sql(&format!(
            "UPDATE payout_control SET incarnation = '{incarnation}'"
        ))
        .await;
    first.commit().await.unwrap();

    let run = repairing.await.unwrap().unwrap();

    assert_eq!(run, RepairRun::Confirmed);
    assert_eq!(books.eligibility().await, "REBUILD_PENDING");
}

#[tokio::test]
async fn a_writer_that_changes_during_the_second_read_of_the_candidate_stops_the_history_and_confirms_nothing()
 {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    let first = books.locked("ledger_line").await;

    let (run, ()) = tokio::join!(books.balances.repair(), async {
        books.until_a_statement_waits_for("ledger_line").await;
        let (second, ()) = tokio::join!(books.locked("ledger_line"), async {
            books
                .until(
                    "two waiting for ledger_line",
                    "SELECT count(*) = 2 FROM pg_locks WHERE NOT granted AND relation = 'ledger_line'::regclass",
                )
                .await;
            first.commit().await.unwrap();
        });
        books.until_a_statement_waits_for("ledger_line").await;
        books
            .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
            .await;
        second.commit().await.unwrap();
    });

    assert_eq!(run.unwrap(), RepairRun::Stopped);
    assert_eq!(books.eligibility().await, "GENERATION_UNKNOWN");
    let candidates: i64 =
        sqlx::query_scalar("SELECT count(*) FROM bank_balance_checkpoint_candidate")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    assert_eq!(candidates, 0);
    assert_eq!(books.repairs().await[0].state, "SUPERSEDED");
}

#[tokio::test]
async fn a_quarantined_head_whose_sums_cannot_be_read_is_shown_and_a_watermark_behind_it_stops_the_history()
 {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint SET summed[1] = NULL WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;
    books.repair().await;
    assert_eq!(books.repair().await, RepairRun::Confirmed);
    let answer = books.checkpoint_answer().await;
    assert_eq!(answer["head"]["summed"], Value::Null, "{answer}");
    assert_eq!(answer["repair"]["state"], "CONFIRMED", "{answer}");
    books
        .booked_into_the_bank("top-up-4", "2026-01-12T10:00:00Z", 4)
        .await;
    books.compared_on("2026-01-12", "2026-01-13", 1234).await;
    assert_eq!(books.eligibility().await, "REBUILD_PENDING");
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint SET watermark = '999999999999'::xid8 WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;

    books.compared_on("2026-01-13", "2026-01-14", 1234).await;

    assert_eq!(
        days_and_evidence(&books.observations().await)[4],
        ("2026-01-14", Some("WATERMARK_REGRESSED"), "NOT_COMPARABLE")
    );
    assert_eq!(books.eligibility().await, "WATERMARK_REGRESSED");
    assert_eq!(books.repairs().await[0].state, "SUPERSEDED");
}

#[tokio::test]
async fn a_writer_that_changes_while_a_candidate_waits_stops_the_history_and_supersedes_it() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    assert_eq!(books.repair().await, RepairRun::Confirmed);
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;

    assert_eq!(books.repair().await, RepairRun::Stopped);

    assert_eq!(books.eligibility().await, "GENERATION_UNKNOWN");
    assert_eq!(books.repairs().await[0].state, "SUPERSEDED");
    assert!(
        books.gauge_line("jaypay_bank_balance_checkpoint_fact{fact=\"CANDIDATE_CONFIRMED\"} 0.0")
    );
}

#[tokio::test]
async fn a_repair_bound_to_an_earlier_revision_of_the_state_is_superseded_and_starts_again() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    books
        .sql("UPDATE bank_balance_checkpoint_state SET revision = revision + 1")
        .await;

    assert_eq!(
        books.repair().await,
        RepairRun::Located(Scope::FromStep(chain[0]))
    );
    assert_eq!(books.repair().await, RepairRun::Confirmed);
    assert_eq!(books.repair().await, RepairRun::Confirmed);

    let repairs = books.repairs().await;
    assert_eq!(repairs.len(), 2, "{repairs:?}");
    assert_eq!(repairs[0].superseded_why.as_deref(), Some("STATE_MOVED"));
    assert_eq!(repairs[1].state, "CONFIRMED");
    assert_eq!(books.eligibility().await, "REBUILD_PENDING");
}

#[tokio::test]
async fn the_checkpoint_answers_the_latest_reads_of_a_repair_and_its_complete_ones() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    books
        .sql(
            "INSERT INTO bank_balance_checkpoint_repair_read (repair_id, ordinal, watermark, cut_off, \
               vector, snapshot_xmin, scan_finished, complete, failure, read_at) \
             SELECT repair_id, ordinal, watermark, cut_off, NULL, NULL, false, false, \
               'TIMED_OUT', now() \
             FROM bank_balance_checkpoint_repair, generate_series(1, 60) ordinal",
        )
        .await;

    let answer = books.checkpoint_answer().await;

    assert_eq!(answer["repair"]["readsKept"], 60, "{answer}");
    let reads = answer["repair"]["reads"].as_array().unwrap();
    assert_eq!(reads.len(), 20);
    assert_eq!(reads[0]["ordinal"], 41);
    assert_eq!(reads[19]["ordinal"], 60);
}

#[tokio::test]
async fn a_repair_walks_on_a_pool_of_two_and_leaves_each_connection_its_statement_timeout() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    let pool = Pool {
        size: 2,
        wait: Duration::from_secs(2),
        ..Pool::default()
    };
    let configured = format!("{}ms", pool.statement.as_millis());
    let small = Database::connect_sized(
        &books._postgres.url,
        None,
        &Metrics::default(),
        Duration::from_secs(10),
        pool,
    )
    .await
    .unwrap();
    let balances = Books::balances_on(&small, &books.settings, &Metrics::default());

    assert_eq!(
        balances.repair().await.unwrap(),
        RepairRun::Located(Scope::FromStep(chain[0]))
    );

    let mut first = small.pool().acquire().await.unwrap();
    let mut second = small.pool().acquire().await.unwrap();
    for connection in [&mut first, &mut second] {
        let timeout: String = sqlx::query_scalar(
            "SELECT setting || unit FROM pg_settings WHERE name = 'statement_timeout'",
        )
        .fetch_one(&mut **connection)
        .await
        .unwrap();
        assert_eq!(timeout, configured);
    }
}

#[tokio::test]
async fn a_repair_waiting_on_a_pool_of_two_leaves_a_connection_to_the_postings() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    let small = Database::connect_sized(
        &books._postgres.url,
        None,
        &Metrics::default(),
        Duration::from_secs(10),
        Pool {
            size: 2,
            wait: Duration::from_secs(2),
            ..Pool::default()
        },
    )
    .await
    .unwrap();
    let balances = Books::balances_on(&small, &books.settings, &Metrics::default());
    let holder = books.locked("bank_balance_checkpoint").await;
    let repairing = tokio::spawn(async move { balances.repair().await });
    books
        .until_a_statement_waits_for("bank_balance_checkpoint")
        .await;

    let posting = tokio::time::timeout(Duration::from_millis(300), small.pool().acquire()).await;
    let posted = matches!(posting, Ok(Ok(_)));
    drop(posting);
    holder.rollback().await.unwrap();
    let _ = repairing.await.unwrap();

    assert!(posted);
}

#[tokio::test]
async fn a_repair_reading_beside_a_verification_on_a_pool_of_two_leaves_a_connection_to_the_postings()
 {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    let small = Database::connect_sized(
        &books._postgres.url,
        None,
        &Metrics::default(),
        Duration::from_secs(10),
        Pool {
            size: 2,
            wait: Duration::from_secs(2),
            ..Pool::default()
        },
    )
    .await
    .unwrap();
    let balances = Books::balances_on(&small, &books.settings, &Metrics::default());
    let verifying = small.pool().acquire().await.unwrap();
    let holder = books.locked("ledger_line").await;
    let repairing = tokio::spawn(async move { balances.repair().await });
    books.until_a_statement_waits_for("ledger_line").await;

    let posting = tokio::time::timeout(Duration::from_millis(300), small.pool().acquire()).await;
    let posted = matches!(posting, Ok(Ok(_)));
    drop(posting);
    holder.rollback().await.unwrap();
    let _ = repairing.await.unwrap();
    drop(verifying);

    assert!(posted);
}

#[tokio::test]
async fn a_repair_waiting_for_a_comparison_on_a_pool_of_two_leaves_a_connection_to_the_postings() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    let small = Database::connect_sized(
        &books._postgres.url,
        None,
        &Metrics::default(),
        Duration::from_secs(10),
        Pool {
            size: 2,
            wait: Duration::from_secs(2),
            ..Pool::default()
        },
    )
    .await
    .unwrap();
    let balances = Books::balances_on(&small, &books.settings, &Metrics::default());
    let mut comparison = small.pool().begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'))")
        .execute(&mut *comparison)
        .await
        .unwrap();
    let repairing = tokio::spawn(async move { balances.repair().await });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;

    let posting = tokio::time::timeout(Duration::from_millis(300), small.pool().acquire()).await;
    let posted = matches!(posting, Ok(Ok(_)));
    drop(posting);
    comparison.rollback().await.unwrap();
    let _ = repairing.await.unwrap();

    assert!(posted);
}

#[tokio::test]
async fn an_incarnation_replaced_while_a_read_of_the_candidate_is_kept_is_not_held_up_and_stops_the_history()
 {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    let holder = books.locked("bank_balance_checkpoint_candidate").await;
    let balances = books.balances.clone();
    let repairing = tokio::spawn(async move { balances.repair().await });
    books
        .until_a_statement_waits_for("bank_balance_checkpoint_candidate")
        .await;

    books
        .sql(
            "SET lock_timeout = '300ms'; UPDATE payout_control SET incarnation = gen_random_uuid()",
        )
        .await;
    holder.rollback().await.unwrap();

    assert_eq!(repairing.await.unwrap().unwrap(), RepairRun::Stopped);
    assert_eq!(books.eligibility().await, "GENERATION_UNKNOWN");
    assert_eq!(books.repairs().await[0].state, "SUPERSEDED");
}

#[tokio::test]
async fn an_incarnation_seen_replaced_under_the_lock_as_a_read_is_kept_stops_the_history_although_it_comes_back()
 {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    let original: String = sqlx::query_scalar("SELECT incarnation::text FROM payout_control")
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    let holder = books.locked("bank_balance_checkpoint_candidate").await;
    let balances = books.balances.clone();
    let repairing = tokio::spawn(async move { balances.repair().await });
    books
        .until_a_statement_waits_for("bank_balance_checkpoint_candidate")
        .await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;
    let pool = books.database.pool().clone();
    let comparing = tokio::spawn(async move {
        let mut comparison = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL lock_timeout = '10s'")
            .execute(&mut *comparison)
            .await
            .unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'))")
            .execute(&mut *comparison)
            .await
            .unwrap();
        comparison
    });
    books.until_waiting_for_the_lock_of_the_comparison(1).await;
    holder.rollback().await.unwrap();
    let comparison = comparing.await.unwrap();
    books
        .sql(&format!(
            "UPDATE payout_control SET incarnation = '{original}'"
        ))
        .await;
    let _ = tokio::time::timeout(
        Duration::from_secs(1),
        books.until_waiting_for_the_lock_of_the_comparison(1),
    )
    .await;
    comparison.commit().await.unwrap();

    assert_eq!(repairing.await.unwrap().unwrap(), RepairRun::Stopped);
    assert_eq!(books.eligibility().await, "GENERATION_UNKNOWN");
}

#[tokio::test]
async fn a_repair_with_nothing_quarantined_does_not_wait_on_the_findings_under_the_lock_of_the_comparison()
 {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    let holder = books.locked("bank_balance_integrity_event").await;

    let idle = tokio::time::timeout(Duration::from_secs(2), books.repair()).await;
    holder.rollback().await.unwrap();

    assert_eq!(idle.ok(), Some(RepairRun::NothingToRepair));
}

#[tokio::test]
async fn a_repair_cancelled_while_it_waits_gives_its_lock_back() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    let holder = books.locked("bank_balance_checkpoint").await;
    let balances = books.balances.clone();
    let cancelled = tokio::spawn(async move { balances.repair().await });
    books
        .until_a_statement_waits_for("bank_balance_checkpoint")
        .await;
    cancelled.abort();
    let _ = cancelled.await;
    drop(holder);
    let elsewhere = Database::connect(&books._postgres.url, None, &Metrics::default())
        .await
        .unwrap();
    let other = Books::balances_on(&elsewhere, &books.settings, &Metrics::default());

    let mut run = RepairRun::AnotherInstance;
    for _ in 0..100 {
        run = other.repair().await.unwrap();
        if run != RepairRun::AnotherInstance {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }

    assert_ne!(run, RepairRun::AnotherInstance);
}

#[tokio::test]
async fn a_step_whose_sums_cannot_be_read_repairs_from_the_root() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint SET summed[1] = NULL WHERE checkpoint_id = {}",
            chain[1]
        ))
        .await;

    assert_eq!(
        books.repair().await,
        RepairRun::Located(Scope::Root(Broken::Unreadable))
    );
}

#[tokio::test]
async fn a_checkpoint_keeps_each_of_its_sums_as_a_flat_list_that_starts_at_one() {
    let books = Books::start().await;
    books.chain_of_three_days().await;

    for (column, shape) in [
        ("summed", "'[0:6]={1,2,3,4,5,6,7}'"),
        ("summed", "'{{1},{2},{3},{4},{5},{6},{7}}'"),
        ("closed_since", "'[2:8]={1,2,3,4,5,6,7}'"),
        ("dated_since", "'{{1},{2},{3},{4},{5},{6},{7}}'"),
    ] {
        let refused = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE bank_balance_checkpoint SET {column} = {shape}::bigint[]"
        )))
        .execute(books.owner.pool())
        .await
        .unwrap_err();
        assert_eq!(
            refused
                .as_database_error()
                .and_then(|failure| failure.code())
                .as_deref(),
            Some("23514"),
            "{column} {shape}: {refused}"
        );
    }
}

#[tokio::test]
async fn a_head_whose_sums_cannot_be_read_repairs_from_the_root_and_a_candidate_is_confirmed() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint SET summed[1] = NULL WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;

    assert_eq!(
        books.repair().await,
        RepairRun::Located(Scope::Root(Broken::Unreadable))
    );
    assert_eq!(books.repair().await, RepairRun::Confirmed);
}

#[tokio::test]
async fn a_replacement_keeps_the_sums_of_the_head_it_replaces_also_when_one_cannot_be_read() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint SET summed[1] = NULL WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;
    books.repair().await;
    assert_eq!(books.repair().await, RepairRun::Confirmed);

    books
        .sql(&format!(
            "INSERT INTO bank_balance_checkpoint_request (request_id, staff, action, target, \
               state_revision, reason, digest_version, body_digest, answer) \
             VALUES (gen_random_uuid(), 'kim', 'APPROVE_CANDIDATE', 'candidate', 1, 'checked', 1, \
               'digest', '{{}}'); \
             INSERT INTO bank_balance_checkpoint_replacement (candidate_id, request_id, \
               replaced_checkpoint_id, root_checkpoint_id, kept, rebuilt, scope, staff, reason) \
             SELECT candidate.candidate_id, (SELECT request_id FROM bank_balance_checkpoint_request), \
               head.checkpoint_id, {root}, head.summed, ARRAY[0, 0, 0, 0, 0, 0, 0]::bigint[], \
               'ROOT', 'kim', 'checked' \
             FROM bank_balance_checkpoint_candidate candidate, bank_balance_checkpoint head \
             WHERE head.checkpoint_id = {head}",
            root = chain[0],
            head = chain[2]
        ))
        .await;
}

#[tokio::test]
async fn a_verification_that_keeps_findings_but_cannot_count_them_keeps_the_incident() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books.verify().await;
    assert_eq!(books.eligibility().await, "VERIFIED");
    books
        .lines_added_later_to("top-up-1", &[("BANK", "", 1), ("WALLET", "7", -1)])
        .await;
    let holder = books.locked("bank_balance_integrity_event").await;

    books.verify().await;
    drop(holder);

    assert_eq!(books.eligibility().await, "INTEGRITY_FINDING");
    let found: i64 = sqlx::query_scalar("SELECT count(*) FROM bank_balance_integrity_finding")
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    assert_eq!(found, 2);
}

#[tokio::test]
async fn a_state_written_elsewhere_under_a_confirmed_candidate_supersedes_it_at_once() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    assert_eq!(books.repair().await, RepairRun::Confirmed);
    let pending = books.state_revision().await;
    let holder = books.locked("ledger_line").await;

    books.balances.verify_sums(VerifyWhen::Now).await.unwrap();
    drop(holder);

    let verified = books.checkpoint_verifications().await;
    assert_eq!(verified.last().unwrap().state, "VERIFICATION_FAILED");
    assert_eq!(
        verified.last().unwrap().eligibility_after.as_deref(),
        Some("SUM_MISMATCH")
    );
    assert!(books.state_revision().await > pending);
    assert_eq!(books.eligibility().await, "SUM_MISMATCH");
    assert_eq!(books.repairs().await[0].state, "SUPERSEDED");
}

#[tokio::test]
async fn a_repair_whose_progress_moved_under_it_writes_nothing() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;
    let holder = books.locked("ledger_line").await;
    let balances = books.balances.clone();
    let behind = tokio::spawn(async move { balances.repair().await });
    books.until_a_statement_waits_for("ledger_line").await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint_repair SET cursor_checkpoint_id = {0}, \
               (validated, validated_watermark, validated_cut_off) = \
               (SELECT summed, watermark, cut_off FROM bank_balance_checkpoint WHERE checkpoint_id = {0})",
            chain[1]
        ))
        .await;
    drop(holder);

    assert_eq!(behind.await.unwrap().unwrap(), RepairRun::Superseded);

    let cursor: Option<i64> =
        sqlx::query_scalar("SELECT cursor_checkpoint_id FROM bank_balance_checkpoint_repair")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    assert_eq!(cursor, Some(chain[1]));
}

#[tokio::test]
async fn a_walk_that_resumes_at_a_step_whose_sums_moved_since_widens_the_repair_to_the_root() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;
    books
        .sql("ALTER TABLE ledger_entry RENAME COLUMN recorded_at TO recorded_at_for_a_while")
        .await;
    assert_eq!(books.repair().await, RepairRun::Locating);
    books
        .sql("ALTER TABLE ledger_entry RENAME COLUMN recorded_at_for_a_while TO recorded_at")
        .await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint_repair SET cursor_checkpoint_id = {0}, \
               (validated, validated_watermark, validated_cut_off) = \
               (SELECT summed, watermark, cut_off FROM bank_balance_checkpoint WHERE checkpoint_id = {0})",
            chain[1]
        ))
        .await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 3 WHERE checkpoint_id = {}",
            chain[1]
        ))
        .await;

    assert_eq!(
        books.repair().await,
        RepairRun::Located(Scope::Root(Broken::Lineage))
    );
}

#[tokio::test]
async fn a_walk_that_resumes_at_a_step_whose_boundary_moved_since_widens_the_repair_to_the_root() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;
    books
        .sql("ALTER TABLE ledger_entry RENAME COLUMN recorded_at TO recorded_at_for_a_while")
        .await;
    assert_eq!(books.repair().await, RepairRun::Locating);
    books
        .sql("ALTER TABLE ledger_entry RENAME COLUMN recorded_at_for_a_while TO recorded_at")
        .await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint_repair SET cursor_checkpoint_id = {0}, \
               (validated, validated_watermark, validated_cut_off) = \
               (SELECT summed, watermark, cut_off FROM bank_balance_checkpoint WHERE checkpoint_id = {0})",
            chain[1]
        ))
        .await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint SET cut_off = cut_off - interval '1 second' WHERE checkpoint_id = {}",
            chain[1]
        ))
        .await;

    assert_eq!(
        books.repair().await,
        RepairRun::Located(Scope::Root(Broken::Lineage))
    );
}

#[tokio::test]
async fn a_walk_that_resumes_at_a_step_built_on_another_since_widens_the_repair_to_the_root() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;
    books
        .sql("ALTER TABLE ledger_entry RENAME COLUMN recorded_at TO recorded_at_for_a_while")
        .await;
    assert_eq!(books.repair().await, RepairRun::Locating);
    books
        .sql("ALTER TABLE ledger_entry RENAME COLUMN recorded_at_for_a_while TO recorded_at")
        .await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint_repair SET cursor_checkpoint_id = {0}, \
               (validated, validated_watermark, validated_cut_off) = \
               (SELECT summed, watermark, cut_off FROM bank_balance_checkpoint WHERE checkpoint_id = {0})",
            chain[1]
        ))
        .await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint SET built_on_checkpoint_id = {} WHERE checkpoint_id = {}",
            chain[2], chain[1]
        ))
        .await;

    assert_eq!(
        books.repair().await,
        RepairRun::Located(Scope::Root(Broken::Lineage))
    );
}

#[tokio::test]
async fn a_step_whose_sums_move_while_it_is_recounted_widens_the_repair_to_the_root() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id = {}",
            chain[2]
        ))
        .await;
    let holder = books.locked("ledger_line").await;
    let balances = books.balances.clone();
    let walking = tokio::spawn(async move { balances.repair().await });
    books.until_a_statement_waits_for("ledger_line").await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 3 WHERE checkpoint_id = {}",
            chain[0]
        ))
        .await;
    drop(holder);

    assert_eq!(
        walking.await.unwrap().unwrap(),
        RepairRun::Located(Scope::Root(Broken::Lineage))
    );
}

#[tokio::test]
async fn the_first_walk_of_a_repair_recounts_no_more_than_its_budget() {
    let books = Books::start().await;
    books
        .booked_into_the_bank("top-up-1", "2026-01-09T10:00:00Z", 1000)
        .await;
    let first = time::Date::from_calendar_date(2026, time::Month::January, 10).unwrap();
    let mut after = String::new();
    for day in 0..202 {
        let today = (first + time::Duration::days(day)).to_string();
        books.compared_on(&after, &today, 1000).await;
        after = today;
    }
    let chain = books.checkpoint_ids().await;
    assert_eq!(chain.len(), 202);
    books
        .quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id = {}",
            chain[201]
        ))
        .await;

    assert_eq!(books.repair().await, RepairRun::Locating);

    let cursor: Option<i64> =
        sqlx::query_scalar("SELECT cursor_checkpoint_id FROM bank_balance_checkpoint_repair")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    assert_eq!(cursor, Some(chain[199]));
}

#[tokio::test]
async fn a_read_whose_scan_fails_keeps_the_reason_of_the_failure() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    let holder = books.locked("bank_balance_integrity_event").await;

    books.repair().await;
    drop(holder);

    let (vector_read, complete, failure): (bool, bool, Option<String>) = sqlx::query_as(
        "SELECT vector IS NOT NULL, complete, failure FROM bank_balance_checkpoint_repair_read \
         WHERE ordinal = 1",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert!(vector_read);
    assert!(!complete);
    assert_eq!(failure.as_deref(), Some("LOCK_NOT_AVAILABLE"));
}

#[tokio::test]
async fn a_repair_that_cannot_read_the_findings_gives_them_up_within_the_lock_wait_of_its_pool() {
    use sqlx::Connection;
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    let mut holder = sqlx::PgConnection::connect_with(
        &(*books.owner.pool().connect_options())
            .clone()
            .options([("idle_in_transaction_session_timeout", "0")]),
    )
    .await
    .unwrap();
    let mut holding = holder.begin().await.unwrap();
    sqlx::query("LOCK TABLE bank_balance_integrity_finding IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *holding)
        .await
        .unwrap();
    let patient = Books::balances_timed(
        &books.database,
        &books.settings,
        &Metrics::default(),
        BalanceTiming {
            verifies_the_sums_for_at_most: Duration::from_secs(60),
            a_verification_waits_for_a_comparison_for_at_most: Duration::from_secs(60),
            ..BALANCE_TIMING
        },
    );

    let run = tokio::time::timeout(Duration::from_secs(20), patient.repair()).await;
    holding.rollback().await.unwrap();

    assert!(
        run.is_ok(),
        "the repair still waited on the findings after 20 s"
    );
}

#[tokio::test]
async fn a_head_whose_boundary_moved_while_it_is_repaired_supersedes_the_repair_and_is_repaired_at_its_boundary_now()
 {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    assert_eq!(books.repair().await, RepairRun::Located(Scope::FromStep(1)));
    let head = books.head().await.unwrap();
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint SET cut_off = cut_off - interval '1 second' \
             WHERE checkpoint_id = {head}"
        ))
        .await;

    books.repair().await;

    let runs: Vec<(String, Option<String>, bool)> = sqlx::query_as(
        "SELECT repair.state, repair.superseded_why, repair.cut_off = head.cut_off \
         FROM bank_balance_checkpoint_repair repair \
         JOIN bank_balance_checkpoint head ON head.checkpoint_id = repair.head_checkpoint_id \
         ORDER BY repair.repair_id",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(runs[0].0, "SUPERSEDED", "{runs:?}");
    assert_eq!(runs[0].1.as_deref(), Some("STATE_MOVED"));
    assert!(runs[1].2, "{runs:?}");
}

#[tokio::test]
async fn a_repair_waits_for_a_boundary_of_its_head_being_changed_and_is_superseded_by_it() {
    use sqlx::Connection;
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    assert_eq!(books.repair().await, RepairRun::Located(Scope::FromStep(1)));
    let head = books.head().await.unwrap();
    let mut changer = sqlx::PgConnection::connect_with(
        &(*books.owner.pool().connect_options())
            .clone()
            .options([("idle_in_transaction_session_timeout", "0")]),
    )
    .await
    .unwrap();
    let mut changing = changer.begin().await.unwrap();
    sqlx::query(
        "UPDATE bank_balance_checkpoint SET cut_off = cut_off - interval '1 second' \
         WHERE checkpoint_id = $1",
    )
    .bind(head)
    .execute(&mut *changing)
    .await
    .unwrap();
    let balances = books.balances.clone();
    let repairing = tokio::spawn(async move { balances.repair().await });
    books
        .until(
            "the repair waiting for the head being changed",
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE NOT granted AND locktype = 'transactionid')",
        )
        .await;
    changing.commit().await.unwrap();

    repairing.await.unwrap().unwrap();

    let runs: Vec<(String, Option<String>, bool)> = sqlx::query_as(
        "SELECT repair.state, repair.superseded_why, repair.cut_off = head.cut_off \
         FROM bank_balance_checkpoint_repair repair \
         JOIN bank_balance_checkpoint head ON head.checkpoint_id = repair.head_checkpoint_id \
         ORDER BY repair.repair_id",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(runs[0].0, "SUPERSEDED", "{runs:?}");
    assert_eq!(runs[0].1.as_deref(), Some("STATE_MOVED"));
    assert!(runs[1].2, "{runs:?}");
}

#[tokio::test]
async fn a_role_that_may_only_lock_a_checkpoint_holds_its_row_and_changes_nothing_of_it() {
    use sqlx::Connection;
    let books = Books::start().await;
    books.chain_of_three_days().await;
    let head = books.head().await.unwrap();
    books
        .sql(
            "CREATE ROLE locks_only LOGIN; \
             GRANT CONNECT ON DATABASE money TO locks_only; \
             GRANT SELECT, INSERT, UPDATE (row_lock_permit) ON bank_balance_checkpoint TO locks_only",
        )
        .await;
    let mut locker = sqlx::PgConnection::connect_with(
        &(*books.owner.pool().connect_options())
            .clone()
            .username("locks_only")
            .options([("idle_in_transaction_session_timeout", "0")]),
    )
    .await
    .unwrap();
    let mut locking = locker.begin().await.unwrap();
    let held: i64 = sqlx::query_scalar(
        "SELECT checkpoint_id FROM bank_balance_checkpoint WHERE checkpoint_id = $1 FOR SHARE",
    )
    .bind(head)
    .fetch_one(&mut *locking)
    .await
    .unwrap();
    assert_eq!(held, head);
    let mut changing = books.owner.pool().begin().await.unwrap();
    sqlx::query("SET LOCAL lock_timeout = '200ms'")
        .execute(&mut *changing)
        .await
        .unwrap();
    let waited = sqlx::query(
        "UPDATE bank_balance_checkpoint SET cut_off = cut_off WHERE checkpoint_id = $1",
    )
    .bind(head)
    .execute(&mut *changing)
    .await
    .unwrap_err();
    changing.rollback().await.unwrap();
    assert_eq!(code_of(&waited).as_deref(), Some("55P03"), "{waited:?}");
    locking.rollback().await.unwrap();

    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT attname::text || ' = ' || CASE WHEN attidentity = 'a' THEN 'DEFAULT' ELSE attname::text END \
         FROM pg_attribute \
         WHERE attrelid = 'bank_balance_checkpoint'::regclass AND attnum > 0 AND NOT attisdropped \
           AND attname <> 'row_lock_permit' ORDER BY attnum",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert!(columns.len() > 5, "{columns:?}");
    for column in columns {
        let refused = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE bank_balance_checkpoint SET {column}"
        )))
        .execute(&mut locker)
        .await
        .unwrap_err();
        assert_eq!(
            code_of(&refused).as_deref(),
            Some("42501"),
            "{column}: {refused:?}"
        );
    }
    let deleted = sqlx::query("DELETE FROM bank_balance_checkpoint")
        .execute(&mut locker)
        .await
        .unwrap_err();
    assert_eq!(code_of(&deleted).as_deref(), Some("42501"), "{deleted:?}");
    let permitted = sqlx::query("UPDATE bank_balance_checkpoint SET row_lock_permit = true")
        .execute(&mut locker)
        .await
        .unwrap_err();
    assert_eq!(
        code_of(&permitted).as_deref(),
        Some("23514"),
        "{permitted:?}"
    );
}

fn code_of(failure: &sqlx::Error) -> Option<String> {
    failure
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

#[tokio::test]
async fn a_chain_that_cannot_be_read_is_written_as_the_last_failure_of_the_repair() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books
        .sql("ALTER TABLE bank_balance_checkpoint RENAME COLUMN closed_since TO closed_since_for_a_while")
        .await;

    let run = books.balances.repair().await;
    books
        .sql("ALTER TABLE bank_balance_checkpoint RENAME COLUMN closed_since_for_a_while TO closed_since")
        .await;

    assert_eq!(run.ok(), Some(RepairRun::Locating));
    let (scope, last_failure): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT scope, last_failure FROM bank_balance_checkpoint_repair")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    assert_eq!(scope, None);
    assert!(last_failure.is_some());
    assert_eq!(books.repair().await, RepairRun::Located(Scope::FromStep(1)));
}

#[tokio::test]
async fn a_recount_that_fails_for_a_reason_other_than_its_data_walks_again_from_its_cursor() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books
        .sql("ALTER TABLE ledger_entry RENAME COLUMN recorded_at TO recorded_at_for_a_while")
        .await;

    let run = books.repair().await;
    books
        .sql("ALTER TABLE ledger_entry RENAME COLUMN recorded_at_for_a_while TO recorded_at")
        .await;

    assert_eq!(run, RepairRun::Locating);
    let (scope, last_failure): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT scope, last_failure FROM bank_balance_checkpoint_repair")
            .fetch_one(books.database.pool())
            .await
            .unwrap();
    assert_eq!(scope, None);
    assert!(last_failure.is_some());
    assert_eq!(books.repair().await, RepairRun::Located(Scope::FromStep(1)));
}

#[tokio::test]
async fn a_second_repair_worker_does_nothing_while_the_first_holds_its_lock() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    let mut first = books.database.pool().acquire().await.unwrap();
    let held: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_lock(hashtext('bank_balance_checkpoint_repair'))",
    )
    .fetch_one(&mut *first)
    .await
    .unwrap();
    assert!(held);

    assert_eq!(books.repair().await, RepairRun::AnotherInstance);
    assert!(books.repairs().await.is_empty());
}

#[tokio::test]
async fn a_repair_after_an_activation_writes_nothing() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.activated_by_a_newer_release().await;

    assert_eq!(books.repair().await, RepairRun::Fenced);
    assert!(books.repairs().await.is_empty());
}

#[tokio::test]
async fn a_repair_whose_head_was_quarantined_again_from_further_back_is_superseded() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint_state SET quarantined_from_checkpoint_id = {}, \
               revision = revision + 1",
            chain[0]
        ))
        .await;

    assert_eq!(
        books.repair().await,
        RepairRun::Located(Scope::FromStep(chain[0]))
    );

    let repairs = books.repairs().await;
    assert_eq!(repairs.len(), 2, "{repairs:?}");
    assert_eq!(repairs[0].superseded_why.as_deref(), Some("STATE_MOVED"));
}

#[tokio::test]
async fn a_verification_owed_runs_although_the_sums_are_not_due_and_only_its_head_clears_it() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books.verify().await;
    let verified = books.checkpoint_verifications().await.len();
    books
        .sql(&format!(
            "UPDATE bank_balance_checkpoint_state SET verification_owed_for_checkpoint_id = {}, \
               verification_owed_since = now(), head_standing = 'UNVERIFIED', \
               eligibility = 'UNVERIFIED', revision = revision + 1",
            chain[2]
        ))
        .await;

    books
        .balances
        .verify_sums(VerifyWhen::WhenDue)
        .await
        .unwrap();

    assert_eq!(books.checkpoint_verifications().await.len(), verified + 1);
    assert_eq!(books.eligibility().await, "VERIFIED");
    let owed: Option<i64> = sqlx::query_scalar(
        "SELECT verification_owed_for_checkpoint_id FROM bank_balance_checkpoint_state",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert_eq!(owed, None);
    assert!(books.gauge_line("jaypay_bank_balance_checkpoint_verification_owed_seconds 0.0"));
}

const MANAGER: &str = "operator";
const ADMIN: &str = "admin";

impl Books {
    async fn step_as(
        &self,
        path: &str,
        body: Value,
        headers: &[(&str, &str)],
    ) -> (StatusCode, Value) {
        let mut request = self
            .client
            .post(format!("{}{path}", self.service))
            .json(&body);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn step_by(
        &self,
        staff: &str,
        role: &str,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        self.step_as(
            path,
            body,
            &[("x-jaypay-staff", staff), ("x-jaypay-staff-roles", role)],
        )
        .await
    }

    async fn step(&self, role: &str, path: &str, body: Value) -> (StatusCode, Value) {
        self.step_by(STAFF, role, path, body).await
    }

    async fn confirmed_candidate(&self) -> i64 {
        let chain = self.chain_of_three_days().await;
        self.quarantined_by(&format!(
            "UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5 WHERE checkpoint_id >= {}",
            chain[1]
        ))
        .await;
        assert_eq!(
            self.repair().await,
            RepairRun::Located(Scope::FromStep(chain[1]))
        );
        assert_eq!(self.repair().await, RepairRun::Confirmed);
        sqlx::query_scalar("SELECT candidate_id FROM bank_balance_checkpoint_candidate")
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn approval(
        &self,
        candidate_id: i64,
        request: Uuid,
        revision: i64,
    ) -> (StatusCode, Value) {
        self.step(
            MANAGER,
            &format!("/ledger/bank-balance/checkpoints/candidates/{candidate_id}/approval"),
            json!({ "requestId": request.to_string(), "revision": revision, "reason": "two reads agree" }),
        )
        .await
    }

    async fn counted(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn finding_events(&self, event: &str, finding_ids: &[i64]) -> (StatusCode, Value) {
        let revision = self.state_revision().await;
        self.step(
            ADMIN,
            "/ledger/bank-balance/integrity-findings/events",
            json!({
                "requestId": Uuid::now_v7().to_string(),
                "revision": revision,
                "reason": "checked with the team that posted it",
                "event": event,
                "findingIds": finding_ids,
                "trackedAt": "INC-1",
                "explanation": "posted on purpose",
            }),
        )
        .await
    }

    async fn finding_closed(&self, finding_id: i64) -> bool {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM bank_balance_integrity_event \
               WHERE finding_id = $1 AND closes)",
        )
        .bind(finding_id)
        .fetch_one(self.database.pool())
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn a_step_is_taken_only_by_a_staff_member_of_the_admin_console_whose_role_grants_it() {
    let books = Books::start().await;
    let candidate_id = books.confirmed_candidate().await;
    let path = format!("/ledger/bank-balance/checkpoints/candidates/{candidate_id}/approval");
    let revision = books.state_revision().await;
    let body =
        json!({ "requestId": Uuid::now_v7().to_string(), "revision": revision, "reason": "agree" });
    let staff = ("x-jaypay-staff", STAFF);
    let manager = ("x-jaypay-staff-roles", MANAGER);
    let overlong = "s".repeat(65);

    let refusals = [
        (
            vec![("x-jaypay-staff-roles", MANAGER)],
            StatusCode::FORBIDDEN,
            "STAFF_NOT_NAMED",
        ),
        (
            vec![staff, manager, ("x-jaypay-service", "payment-service")],
            StatusCode::FORBIDDEN,
            "CHECKPOINT_STEP_NOT_GRANTED",
        ),
        (
            vec![staff, manager, ("x-jaypay-customer-site", "shop")],
            StatusCode::FORBIDDEN,
            "CHECKPOINT_STEP_NOT_GRANTED",
        ),
        (
            vec![staff, manager, ("x-jaypay-service", overlong.as_str())],
            StatusCode::FORBIDDEN,
            "CHECKPOINT_STEP_NOT_GRANTED",
        ),
        (
            vec![staff],
            StatusCode::FORBIDDEN,
            "CHECKPOINT_STEP_NOT_GRANTED",
        ),
        (
            vec![staff, ("x-jaypay-staff-roles", "viewer")],
            StatusCode::FORBIDDEN,
            "CHECKPOINT_STEP_NOT_GRANTED",
        ),
        (
            vec![
                staff,
                ("x-jaypay-staff-roles", "settlement-admin"),
                ("x-jaypay-staff-groups", "finance"),
            ],
            StatusCode::FORBIDDEN,
            "CHECKPOINT_STEP_NOT_GRANTED",
        ),
    ];
    for (headers, status, error) in refusals {
        let (answered, answer) = books.step_as(&path, body.clone(), &headers).await;
        assert_eq!(
            (answered, answer["error"].as_str()),
            (status, Some(error)),
            "{headers:?} {answer}"
        );
    }
    let (disposed, answer) = books
        .step(
            MANAGER,
            "/ledger/bank-balance/checkpoints/repairs/1/disposition",
            json!({ "requestId": Uuid::now_v7().to_string(), "revision": revision, "reason": "r", "disposition": "d" }),
        )
        .await;
    assert_eq!(
        (disposed, answer["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("CHECKPOINT_STEP_NOT_GRANTED"))
    );
    assert_eq!(
        books
            .counted("SELECT count(*) FROM bank_balance_checkpoint_request")
            .await,
        0
    );
    assert_eq!(books.state_revision().await, revision);

    let (approved, answer) = books
        .step_as(
            &path,
            body,
            &[staff, manager, ("x-jaypay-staff-groups", "risk")],
        )
        .await;
    assert_eq!(approved, StatusCode::OK, "{answer}");
}

#[tokio::test]
async fn an_approval_makes_a_rebuilt_root_the_head_and_its_verification_runs_although_the_sums_are_not_due()
 {
    let books = Books::start().await;
    let candidate_id = books.confirmed_candidate().await;
    let replaced = books.head().await.unwrap();
    let revision = books.state_revision().await;

    let (status, answer) = books.approval(candidate_id, Uuid::now_v7(), revision).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    let root = answer["rootCheckpointId"].as_i64().unwrap();
    assert_eq!(answer["replacedCheckpointId"], replaced);
    assert_eq!(answer["revision"], revision + 1);
    assert_eq!(answer["action"], "APPROVE_CANDIDATE");
    assert!(answer["recountWorkId"].is_i64(), "{answer}");
    assert_eq!(books.head().await, Some(root));
    assert_eq!(books.quarantined_from().await, None);
    assert_eq!(books.eligibility().await, "UNVERIFIED");
    assert_eq!(books.repairs().await[0].state, "APPROVED");
    assert_eq!(
        books
            .counted("SELECT count(*) FROM bank_balance_checkpoint_replacement")
            .await,
        1
    );

    assert!(matches!(
        books
            .balances
            .verify_sums(VerifyWhen::WhenDue)
            .await
            .unwrap(),
        SumsRun::Ended(_) | SumsRun::NotDue
    ));
    assert_eq!(books.eligibility().await, "VERIFIED");
}

#[tokio::test]
async fn an_approval_of_a_revision_that_moved_is_refused_and_writes_nothing() {
    let books = Books::start().await;
    let candidate_id = books.confirmed_candidate().await;
    let revision = books.state_revision().await;
    let head = books.head().await;

    let (status, answer) = books
        .approval(candidate_id, Uuid::now_v7(), revision - 1)
        .await;

    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::CONFLICT, Some("STATE_MOVED"))
    );
    assert_eq!(books.head().await, head);
    assert_eq!(books.state_revision().await, revision);
    assert_eq!(books.repairs().await[0].state, "CONFIRMED");
    assert_eq!(
        books
            .counted("SELECT count(*) FROM bank_balance_checkpoint_request")
            .await,
        0
    );
    assert_eq!(
        books
            .counted("SELECT count(*) FROM bank_balance_checkpoint_replacement")
            .await,
        0
    );
}

#[tokio::test]
async fn a_lost_answer_sent_again_is_the_same_answer_and_another_person_target_or_body_with_its_id_is_refused()
 {
    let books = Books::start().await;
    let candidate_id = books.confirmed_candidate().await;
    let revision = books.state_revision().await;
    let request = Uuid::now_v7();
    let (status, first) = books.approval(candidate_id, request, revision).await;
    assert_eq!(status, StatusCode::OK, "{first}");

    let (again, second) = books.approval(candidate_id, request, revision).await;
    let path = format!("/ledger/bank-balance/checkpoints/candidates/{candidate_id}/approval");
    let body = json!({ "requestId": request.to_string(), "revision": revision, "reason": "two reads agree" });
    let (other_person, by_other) = books.step_by("operator-lee", MANAGER, &path, body).await;
    let (other_body, with_other) = books
        .step(
            MANAGER,
            &path,
            json!({ "requestId": request.to_string(), "revision": revision, "reason": "another reason" }),
        )
        .await;
    let (other_target, at_other) = books.approval(candidate_id + 1, request, revision).await;

    assert_eq!((again, &second), (StatusCode::OK, &first));
    assert_eq!(
        (other_target, at_other["error"].as_str()),
        (StatusCode::CONFLICT, Some("REQUEST_ID_REUSED"))
    );
    assert_eq!(
        (other_person, by_other["error"].as_str()),
        (StatusCode::CONFLICT, Some("REQUEST_ID_REUSED"))
    );
    assert_eq!(
        (other_body, with_other["error"].as_str()),
        (StatusCode::CONFLICT, Some("REQUEST_ID_REUSED"))
    );
    assert_eq!(
        books
            .counted("SELECT count(*) FROM bank_balance_checkpoint_replacement")
            .await,
        1
    );
}

#[tokio::test]
async fn two_approvers_at_once_replace_the_head_once() {
    let books = Books::start().await;
    let candidate_id = books.confirmed_candidate().await;
    let revision = books.state_revision().await;

    let (first, second) = tokio::join!(
        books.approval(candidate_id, Uuid::now_v7(), revision),
        books.approval(candidate_id, Uuid::now_v7(), revision)
    );

    let mut statuses = [first.0, second.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::CONFLICT],
        "{first:?} {second:?}"
    );
    assert_eq!(
        books
            .counted("SELECT count(*) FROM bank_balance_checkpoint_replacement")
            .await,
        1
    );
    assert_eq!(
        books
            .counted("SELECT count(*) FROM bank_balance_checkpoint_request")
            .await,
        1
    );
}

#[tokio::test]
async fn an_approval_waits_for_a_comparison_that_holds_the_checkpoint_and_then_finds_the_state_moved_or_takes_it()
 {
    let books = Books::start().await;
    let candidate_id = books.confirmed_candidate().await;
    let revision = books.state_revision().await;
    let holding = books.holding_the_lock_of_the_comparison().await;

    let approving = books.approval(candidate_id, Uuid::now_v7(), revision);
    let released = async {
        books.until_waiting_for_the_lock_of_the_comparison(1).await;
        holding.rollback().await.unwrap();
    };
    let ((status, answer), ()) = tokio::join!(approving, released);

    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test]
async fn a_step_after_the_payout_control_was_activated_is_refused_and_writes_nothing() {
    let books = Books::start().await;
    let candidate_id = books.confirmed_candidate().await;
    let revision = books.state_revision().await;
    books.activated_by_a_newer_release().await;

    let (status, answer) = books.approval(candidate_id, Uuid::now_v7(), revision).await;

    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::CONFLICT, Some("CHECKPOINT_SUPERSEDED"))
    );
    assert_eq!(
        books
            .counted("SELECT count(*) FROM bank_balance_checkpoint_request")
            .await,
        0
    );
    assert_eq!(books.repairs().await[0].state, "CONFIRMED");
}

#[tokio::test]
async fn a_report_leaves_a_finding_open_and_an_acceptance_after_it_closes_it() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    let finding_id = books.finding_opened().await;

    let (reported, report) = books.finding_events("REPORTED", &[finding_id]).await;
    assert_eq!(reported, StatusCode::OK, "{report}");
    assert!(!books.finding_closed(finding_id).await);

    let (accepted, acceptance) = books
        .finding_events("ACCEPTED_AS_POSTED", &[finding_id])
        .await;
    assert_eq!(accepted, StatusCode::OK, "{acceptance}");
    assert!(books.finding_closed(finding_id).await);
    assert_eq!(acceptance["findingIds"], json!([finding_id]));

    let (again, refused) = books
        .finding_events("ACCEPTED_AS_POSTED", &[finding_id])
        .await;
    assert_eq!(
        (again, refused["error"].as_str()),
        (StatusCode::CONFLICT, Some("FINDING_CLOSED"))
    );
    let (unknown, missing) = books.finding_events("REPORTED", &[finding_id + 1000]).await;
    assert_eq!(
        (unknown, missing["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("FINDING_NOT_FOUND"))
    );
}

#[tokio::test]
async fn two_people_accepting_a_finding_at_once_close_it_once() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    let finding_id = books.finding_opened().await;
    let findings = [finding_id];
    let holding = books.holding_the_lock_of_the_comparison().await;

    let accepting = async {
        tokio::join!(
            books.finding_events("ACCEPTED_AS_POSTED", &findings),
            books.finding_events("ACCEPTED_AS_POSTED", &findings)
        )
    };
    let released = async {
        books.until_waiting_for_the_lock_of_the_comparison(2).await;
        holding.rollback().await.unwrap();
    };
    let ((first, second), ()) = tokio::join!(accepting, released);

    let mut statuses = [first.0, second.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::CONFLICT],
        "{first:?} {second:?}"
    );
    assert_eq!(
        books
            .counted(&format!(
                "SELECT count(*) FROM bank_balance_integrity_event WHERE finding_id = {finding_id} AND closes"
            ))
            .await,
        1
    );
}

#[tokio::test]
async fn a_request_of_more_than_a_hundred_findings_is_refused_whole() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    let finding_id = books.finding_opened().await;
    let ids: Vec<i64> = (finding_id..finding_id + 101).collect();

    let (status, answer) = books.finding_events("REPORTED", &ids).await;

    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("INVALID_FINDING_IDS"))
    );
    assert_eq!(
        books
            .counted("SELECT count(*) FROM bank_balance_integrity_event")
            .await,
        0
    );
}

#[tokio::test]
async fn a_disposition_of_reads_that_differ_starts_a_fresh_pair_from_the_root_and_uses_neither_old_read()
 {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books
        .quarantined_by("UPDATE bank_balance_checkpoint SET summed[4] = summed[4] + 5")
        .await;
    books.repair().await;
    books
        .sql(
            "INSERT INTO bank_balance_checkpoint_repair_read (repair_id, ordinal, watermark, cut_off, \
               vector, snapshot_xmin, lines_not_of_their_entry, lines_unseen, findings_unsettled, \
               scan_finished, complete, read_at) \
             SELECT repair_id, 1, watermark, cut_off, '{1,1,1,1,1,1,1}', watermark, 0, 0, 0, true, \
               true, now() \
             FROM bank_balance_checkpoint_repair",
        )
        .await;
    assert_eq!(books.repair().await, RepairRun::ReadsDiffer);
    let repair_id: i64 = books
        .counted("SELECT max(repair_id) FROM bank_balance_checkpoint_repair")
        .await;
    let revision = books.state_revision().await;

    let (status, answer) = books
        .step(
            ADMIN,
            &format!("/ledger/bank-balance/checkpoints/repairs/{repair_id}/disposition"),
            json!({
                "requestId": Uuid::now_v7().to_string(),
                "revision": revision,
                "reason": "the second read ran on a replica that lagged",
                "disposition": "a replica lagged",
            }),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(books.repair().await, RepairRun::Confirmed);
    let repairs = books.repairs().await;
    assert_eq!(repairs.len(), 2, "{repairs:?}");
    assert_eq!(repairs[1].scope.as_deref(), Some("ROOT"));
    assert_eq!(repairs[1].scope_reason.as_deref(), Some("READS_DISPOSED"));
    assert_eq!(repairs[1].state, "CONFIRMED");
    assert_eq!(
        books
            .counted(&format!(
                "SELECT count(*) FROM bank_balance_checkpoint_repair_read WHERE repair_id = {repair_id}"
            ))
            .await,
        2
    );
    assert_eq!(
        books.candidate().await.map(|(_, revision)| revision),
        Some(books.state_revision().await)
    );
}

#[tokio::test]
async fn a_restart_retires_the_generation_and_the_next_comparison_builds_a_new_root() {
    let books = Books::start().await;
    let chain = books.chain_of_three_days().await;
    books.checkpoint_stopped().await;
    let generation: i64 = books
        .counted("SELECT generation_id FROM bank_balance_checkpoint_state")
        .await;
    let revision = books.state_revision().await;

    let (status, answer) = books
        .step(
            ADMIN,
            "/ledger/bank-balance/checkpoints/restart",
            json!({ "requestId": Uuid::now_v7().to_string(), "revision": revision, "reason": "the watermark regressed after a restore" }),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["retiredGenerationId"], generation);
    assert_eq!(books.head().await, None);
    assert_eq!(
        books
            .counted(&format!(
                "SELECT count(*) FROM bank_balance_generation WHERE generation_id = {generation} AND retired_at IS NOT NULL"
            ))
            .await,
        1
    );
    books
        .booked_into_the_bank("top-up-4", "2026-01-12T10:00:00Z", 4)
        .await;
    books.compared_on("2026-01-12", "2026-01-13", 1234).await;
    let head = books.head().await.unwrap();
    assert!(head > *chain.last().unwrap());
    assert_eq!(
        books
            .counted(&format!(
                "SELECT count(*) FROM bank_balance_checkpoint WHERE checkpoint_id = {head} AND root_checkpoint_id IS NULL"
            ))
            .await,
        1
    );
    let (again, refused) = books
        .step(
            ADMIN,
            "/ledger/bank-balance/checkpoints/restart",
            json!({ "requestId": Uuid::now_v7().to_string(), "revision": books.state_revision().await, "reason": "again" }),
        )
        .await;
    assert_eq!(
        (again, refused["error"].as_str()),
        (StatusCode::CONFLICT, Some("HISTORY_NOT_STOPPED"))
    );
}

#[tokio::test]
async fn ending_the_obligation_of_a_retired_generation_ends_none_of_the_work_of_the_new_one() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books.checkpoint_stopped().await;
    let revision = books.state_revision().await;
    let (_, restart) = books
        .step(
            ADMIN,
            "/ledger/bank-balance/checkpoints/restart",
            json!({ "requestId": Uuid::now_v7().to_string(), "revision": revision, "reason": "restored" }),
        )
        .await;
    books.compared_on("2026-01-12", "2026-01-13", 1230).await;
    let new_generation: i64 = books
        .counted("SELECT generation_id FROM bank_balance_checkpoint_state")
        .await;
    books
        .sql(&format!(
            "INSERT INTO bank_balance_coverage_obligation (reason, generation_id, algorithm_version, first_day, last_day, next_day) \
             SELECT 'ABANDONED_HISTORY', {new_generation}, algorithm_version, first_day, last_day, next_day \
             FROM bank_balance_coverage_obligation LIMIT 1"
        ))
        .await;
    let obligation_id = restart["obligationId"].as_i64().unwrap();

    let (status, answer) = books
        .step(
            ADMIN,
            &format!("/ledger/bank-balance/coverage-obligations/{obligation_id}/end"),
            json!({ "requestId": Uuid::now_v7().to_string(), "revision": books.state_revision().await, "reason": "covered by the new root" }),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        books
            .counted(&format!(
                "SELECT count(*) FROM bank_balance_coverage_obligation WHERE generation_id = {new_generation} AND ended_at IS NULL"
            ))
            .await,
        1
    );
}

#[tokio::test]
async fn the_obligation_of_a_generation_left_when_the_writer_changed_can_be_ended() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    let left: i64 = books
        .counted("SELECT generation_id FROM bank_balance_checkpoint_state")
        .await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;
    books.compared_on("2026-01-12", "2026-01-13", 1230).await;
    assert_ne!(
        books
            .counted("SELECT generation_id FROM bank_balance_checkpoint_state")
            .await,
        left
    );
    let obligation_id: i64 = books
        .counted(&format!(
            "SELECT obligation_id FROM bank_balance_coverage_obligation \
             WHERE generation_id = {left} AND reason = 'ABANDONED_HISTORY'"
        ))
        .await;

    let (status, answer) = books
        .step(
            ADMIN,
            &format!("/ledger/bank-balance/coverage-obligations/{obligation_id}/end"),
            json!({ "requestId": Uuid::now_v7().to_string(), "revision": books.state_revision().await, "reason": "covered by the new root" }),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test]
async fn the_checkpoint_answers_the_id_of_its_confirmed_candidate() {
    let books = Books::start().await;
    let candidate_id = books.confirmed_candidate().await;

    let answer = books.checkpoint_answer().await;

    assert_eq!(answer["repair"]["candidate"]["candidateId"], candidate_id);
}

#[tokio::test]
async fn an_approval_waits_for_an_incarnation_being_replaced_and_is_refused_by_it() {
    use sqlx::Connection;
    let books = Books::start().await;
    let candidate_id = books.confirmed_candidate().await;
    let revision = books.state_revision().await;
    let mut changer = sqlx::PgConnection::connect_with(
        &(*books.owner.pool().connect_options())
            .clone()
            .options([("idle_in_transaction_session_timeout", "0")]),
    )
    .await
    .unwrap();
    let mut changing = changer.begin().await.unwrap();
    sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(&mut *changing)
        .await
        .unwrap();
    let waiting = &books;

    let ((status, answer), ()) = tokio::join!(
        books.approval(candidate_id, Uuid::now_v7(), revision),
        async move {
            waiting
                .until(
                    "the approval waiting for the incarnation being replaced",
                    "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE NOT granted AND locktype = 'transactionid')",
                )
                .await;
            changing.commit().await.unwrap();
        }
    );

    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::CONFLICT, Some("GENERATION_CHANGED")),
        "{answer}"
    );
}

#[tokio::test]
async fn the_obligation_of_a_generation_a_release_before_left_unretired_is_ended_and_retires_it() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    let left: i64 = books
        .counted("SELECT generation_id FROM bank_balance_checkpoint_state")
        .await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;
    books.compared_on("2026-01-12", "2026-01-13", 1230).await;
    books
        .sql(&format!(
            "UPDATE bank_balance_generation SET retired_at = NULL WHERE generation_id = {left}"
        ))
        .await;
    let obligation_id: i64 = books
        .counted(&format!(
            "SELECT obligation_id FROM bank_balance_coverage_obligation \
             WHERE generation_id = {left} AND reason = 'ABANDONED_HISTORY'"
        ))
        .await;

    let (status, answer) = books
        .step(
            ADMIN,
            &format!("/ledger/bank-balance/coverage-obligations/{obligation_id}/end"),
            json!({ "requestId": Uuid::now_v7().to_string(), "revision": books.state_revision().await, "reason": "covered by the new root" }),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        books
            .counted(&format!(
                "SELECT count(*) FROM bank_balance_generation WHERE generation_id = {left} AND retired_at IS NOT NULL"
            ))
            .await,
        1
    );
}

#[tokio::test]
async fn a_step_that_cannot_read_the_findings_is_refused_as_busy_and_keeps_nothing() {
    use sqlx::Connection;
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books.checkpoint_stopped().await;
    let revision = books.state_revision().await;
    let mut holder = sqlx::PgConnection::connect_with(
        &(*books.owner.pool().connect_options())
            .clone()
            .options([("idle_in_transaction_session_timeout", "0")]),
    )
    .await
    .unwrap();
    let mut holding = holder.begin().await.unwrap();
    sqlx::query("LOCK TABLE bank_balance_integrity_finding IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *holding)
        .await
        .unwrap();

    let (status, answer) = books
        .step(
            ADMIN,
            "/ledger/bank-balance/checkpoints/restart",
            json!({ "requestId": Uuid::now_v7().to_string(), "revision": revision, "reason": "restored" }),
        )
        .await;
    holding.rollback().await.unwrap();

    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::SERVICE_UNAVAILABLE, Some("CHECKPOINT_BUSY")),
        "{answer}"
    );
    assert_eq!(
        books
            .counted("SELECT count(*) FROM bank_balance_checkpoint_request")
            .await,
        0
    );
    assert_eq!(books.state_revision().await, revision);
}

#[tokio::test]
async fn a_step_whose_reason_holds_a_nul_character_is_refused_before_it_is_written() {
    let books = Books::start().await;
    books.chain_of_three_days().await;
    books.checkpoint_stopped().await;

    let (status, answer) = books
        .step(
            ADMIN,
            "/ledger/bank-balance/checkpoints/restart",
            json!({ "requestId": Uuid::now_v7().to_string(), "revision": books.state_revision().await, "reason": "restored\u{0}" }),
        )
        .await;

    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("REASON_REQUIRED")),
        "{answer}"
    );
}

#[tokio::test]
async fn a_deciding_slot_keeps_bank_statement_inquiry_and_recording_open() {
    let books = Books::start().await;
    let worker = money_service::reconciliations(
        &books.database,
        &books.settings,
        &Metrics::default(),
        "deciding",
        2,
        support::RECONCILIATION_TIMING,
    );
    sqlx::query(
        "INSERT INTO payout_budget_limit (incarnation, round_id, currency, merchant_id, round_count,
              round_amount, unresolved_count, unresolved_amount)
         SELECT incarnation, 1, 'KRW', merchant, 0, 0, 0, 0 FROM payout_control
         CROSS JOIN (VALUES (NULL::bigint), (1)) AS merchants(merchant)",
    )
    .execute(books.owner.pool())
    .await
    .unwrap();
    let claim = worker
        .store()
        .claim_deciding_slot(Duration::from_secs(3600), Duration::from_secs(300))
        .await
        .unwrap()
        .unwrap();
    books
        .banking
        .answer("", reconciled("2026-01-10", 0, [0, 0, 0], [0, 0]));
    books.compare().await;
    let compared = books.comparisons().await;
    assert_eq!(compared.len(), 1);
    assert_eq!(compared[0]["day"], "2026-01-10");
    assert_eq!(compared[0]["outcome"], "AGREES");
    let owner: Option<i64> = sqlx::query_scalar("SELECT deciding_run_id FROM payout_control")
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    assert_eq!(owner, Some(claim.run_id));
}
