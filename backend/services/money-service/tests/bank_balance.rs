mod support;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{database::Database, http_client::Url, metrics::Metrics};
use money_service::{
    BALANCE_READS_THE_LEDGER_FOR_AT_MOST, Balances, DEADLINE_ATTEMPTS, Settings,
    adapter::{metrics::BankBalanceGauges, web},
};
use serde_json::{Value, json};
use support::{NOWHERE, Postgres, RECHARGE_TIMING, TEST_TIMEOUT, serve, url};

const STAFF: &str = "operator-kim";

#[derive(Clone, Default)]
struct PretendBanking {
    answers: Arc<Mutex<HashMap<String, Value>>>,
    silent: Arc<Mutex<bool>>,
}

impl PretendBanking {
    fn answer(&self, after: &str, answer: Value) {
        self.answers
            .lock()
            .unwrap()
            .insert(after.to_owned(), answer);
    }

    fn silent(&self, silent: bool) {
        *self.silent.lock().unwrap() = silent;
    }

    async fn start(&self) -> Url {
        let router = Router::new()
            .route(
                "/banking/statement-reconciliation/balance",
                get(balance_of_the_pretend_bank),
            )
            .with_state(self.clone());
        url(serve(router).await)
    }
}

async fn balance_of_the_pretend_bank(
    State(banking): State<PretendBanking>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    if *banking.silent.lock().unwrap() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let after = pairs
        .iter()
        .find(|(key, _)| key == "after")
        .map(|(_, value)| value.clone())
        .unwrap_or_default();
    let answer = banking
        .answers
        .lock()
        .unwrap()
        .get(&after)
        .cloned()
        .unwrap_or_else(|| json!({ "state": "NOT_DUE_YET", "day": null }));
    Json(answer).into_response()
}

fn reconciled(day: &str, closing_balance: i64, moved: [i64; 3], explained: [i64; 2]) -> Value {
    json!({
        "state": "RECONCILED",
        "day": day,
        "outcome": null,
        "revision": 2,
        "cutOff": format!("{day}T15:00:00Z"),
        "closingBalance": closing_balance,
        "statementDifferences": explained[0],
        "bookedAfterTheCutOff": explained[1],
        "beforeTheFirstStatement": 0,
        "movedRemittances": moved[0],
        "movedPayouts": moved[1],
        "movedOther": moved[2],
    })
}

struct Books {
    database: Database,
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
        let postgres = Postgres::start().await;
        let database = postgres.database().await;
        database.migrate(postgres.migrations()).await.unwrap();
        let banking = PretendBanking::default();
        let settings = Settings {
            membership: Url::parse(NOWHERE).unwrap(),
            banking: banking.start().await,
            request_timeout: TEST_TIMEOUT,
            recharge: RECHARGE_TIMING,
            deadline_attempts: DEADLINE_ATTEMPTS,
            tiers: support::owner_tiers(),
            approval_waits_at_most: support::APPROVAL_WAITS_AT_MOST,
            holds_open: true,
            top_ups_open: true,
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
            _postgres: postgres,
        }
    }

    fn balances_on(database: &Database, settings: &Settings, metrics: &Metrics) -> Balances {
        Self::balances_reading_for(
            database,
            settings,
            metrics,
            BALANCE_READS_THE_LEDGER_FOR_AT_MOST,
        )
    }

    fn balances_reading_for(
        database: &Database,
        settings: &Settings,
        metrics: &Metrics,
        at_most: Duration,
    ) -> Balances {
        money_service::bank_balances(
            database.clone(),
            settings,
            BankBalanceGauges::new(metrics),
            metrics.clone(),
            at_most,
        )
        .unwrap()
    }

    async fn sql(&self, sql: &str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(self.database.pool())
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
            .execute(self.database.pool())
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
    books.banking.answer(
        "2026-01-10",
        reconciled("2026-01-11", 1000, [0, 0, 1000], [0, 0]),
    );
    books
        .booked_into_the_bank("top-up-1", "2026-01-10T10:00:00Z", 1000)
        .await;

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
async fn a_comparison_counts_again_the_sums_a_release_before_counted_as_held_by_the_end_of_a_key() {
    let books = Books::start().await;
    books.banking.answer(
        "2026-01-08",
        reconciled("2026-01-10", 500, [0, 0, 500], [0, 0]),
    );
    books
        .booked_into_the_bank("order-1-held", "2026-01-05T10:00:00Z", 500)
        .await;
    books
        .sql(
            "INSERT INTO bank_balance_comparison (day, outcome, attempts, cut_off, statement_revision, \
               ledger_balance, bank_balance, unexplained, compared_at, summed_until, openings_summed, \
               remittances_summed, payouts_summed, other_summed, recharges_held_summed) \
             VALUES ('2026-01-08', 'EXPLAINED', 1, '2026-01-08 15:00:00+00', 1, 500, 0, 0, now(), \
               '2026-01-07 15:00:00+00', 0, 0, 0, 0, 500)",
        )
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
    let mut written_late = books.database.pool().begin().await.unwrap();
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
