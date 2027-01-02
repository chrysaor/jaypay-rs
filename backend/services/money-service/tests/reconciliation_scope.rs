#[path = "reconciliation_scope/kept_sum_measured.rs"]
mod kept_sum_measured;
mod support;

use std::{net::SocketAddr, sync::Arc, time::Duration};

use jaypay_common::{database::Database, metrics::Metrics};
use money_service::{
    ON_DEMAND_RECONCILIATION_BUDGET, Reconciliations,
    adapter::{
        metrics::{LedgerGauges, ReconciliationMetrics},
        reconciliation::{PgReconciliations, reconciliation_pool},
        web::reconciliation_routes,
    },
    application::{AskedReads, ReconciliationTiming},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{ASKED_AT_ONCE, Postgres, WarningsOnFailure, asked, serve};

const BALANCED_IN_WON: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('opening', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('opening', 'BANK', '', 1000, 'KRW'), ('opening', 'FEE_REVENUE', '', -1000, 'KRW')";

struct Books {
    _warnings: WarningsOnFailure,
    _postgres: Postgres,
    database: Database,
    address: SocketAddr,
}

impl Books {
    async fn start() -> Self {
        Self::answering_within(Duration::from_secs(5)).await
    }

    async fn answering_within(budget: Duration) -> Self {
        Self::on(Postgres::start().await, budget, ASKED_AT_ONCE).await
    }

    async fn on(postgres: Postgres, budget: Duration, asked: AskedReads) -> Self {
        let warnings = WarningsOnFailure::default();
        let database = postgres.database().await;
        sqlx::raw_sql(BALANCED_IN_WON)
            .execute(postgres.owner().await.pool())
            .await
            .unwrap();
        let metrics = Metrics::default();
        let reconciliations = Arc::new(Reconciliations::new(
            PgReconciliations::new(
                database.pool().clone(),
                reconciliation_pool(&database, 2),
                "scoper",
                LedgerGauges::new(&metrics),
                ReconciliationMetrics::new(&metrics),
                crate::support::business_zone(),
            ),
            ReconciliationTiming {
                every: Duration::from_secs(60 * 60),
                scheduled_budget: budget,
                on_demand_budget: budget,
                abandoned_after: Duration::from_millis(200),
                asked,
            },
        ));
        let address = serve(reconciliation_routes(reconciliations)).await;
        Self {
            _warnings: warnings,
            _postgres: postgres,
            database,
            address,
        }
    }

    async fn holding(&self, sql: &'static str) {
        sqlx::raw_sql("DELETE FROM account_balance; DELETE FROM ledger_hold; DELETE FROM wallet")
            .execute(self._postgres.owner().await.pool())
            .await
            .unwrap();
        sqlx::raw_sql(sql)
            .execute(self._postgres.owner().await.pool())
            .await
            .unwrap();
    }

    async fn get(&self, path: &str) -> Value {
        let response = reqwest::get(format!("http://{}{path}", self.address))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.json().await.unwrap()
    }

    async fn read(&self) -> Value {
        self.get("/ledger/reconciliation?freshness=strict").await
    }

    async fn kept(&self, read: &Value) -> Value {
        self.get(&format!(
            "/ledger/reconciliation/runs/{}",
            read["runId"].as_i64().unwrap()
        ))
        .await
    }

    async fn rows_kept(&self, read: &Value) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM ledger_reconciliation_merchant_difference WHERE run_id = $1",
        )
        .bind(read["runId"].as_i64().unwrap())
        .fetch_one(self.database.pool())
        .await
        .unwrap()
    }
}

fn scope_of(read: &Value) -> Value {
    json!({
        "scope": read["scope"],
        "merchantOverflow": read["merchantOverflow"],
        "merchantDifferenceCount": read["merchantDifferenceCount"],
        "merchantsDiffering": read["merchantsDiffering"],
        "merchantDifferences": read["merchantDifferences"],
    })
}

async fn assert_kept_as_answered(books: &Books, read: &Value) {
    let kept = books.kept(read).await;
    assert_eq!(scope_of(&kept), scope_of(read));
    assert_eq!(kept["algorithmVersion"], 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ledger_that_reconciles_is_clean_under_contract_2() {
    let books = Books::start().await;

    let read = books.read().await;

    assert_eq!(read["result"], "PASS");
    assert_eq!(read["contract"], 2);
    assert_eq!(
        scope_of(&read),
        json!({
            "scope": "CLEAN",
            "merchantOverflow": false,
            "merchantDifferenceCount": 0,
            "merchantsDiffering": [],
            "merchantDifferences": [],
        })
    );
    assert_kept_as_answered(&books, &read).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_whose_payables_differ_is_named_and_kept_with_its_run() {
    let books = Books::start().await;
    books
        .holding(
            "INSERT INTO account_balance (account_type, account_owner, currency, booked) VALUES \
             ('MERCHANT_PAYABLES', '9', 'KRW', 300), ('MERCHANT_PAYABLES', '9', 'USD', 20), \
             ('MERCHANT_PAYABLES', '12', 'KRW', 5)",
        )
        .await;

    let read = books.read().await;

    assert_eq!(read["result"], "MISMATCH");
    assert_eq!(
        scope_of(&read),
        json!({
            "scope": "MERCHANT_ONLY",
            "merchantOverflow": false,
            "merchantDifferenceCount": 3,
            "merchantsDiffering": ["9", "12"],
            "merchantDifferences": [
                {"merchantId": "12", "currency": "KRW", "booked": 5, "ledgerBalance": 0, "reserved": 0, "openHolds": 0},
                {"merchantId": "9", "currency": "KRW", "booked": 300, "ledgerBalance": 0, "reserved": 0, "openHolds": 0},
                {"merchantId": "9", "currency": "USD", "booked": 20, "ledgerBalance": 0, "reserved": 0, "openHolds": 0},
            ],
        })
    );
    assert_eq!(books.rows_kept(&read).await, 3);
    assert_kept_as_answered(&books, &read).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hundred_rows_over_two_currencies_are_listed_and_one_more_makes_the_run_global() {
    let books = Books::start().await;
    books
        .holding(
            "INSERT INTO account_balance (account_type, account_owner, currency, booked) \
             SELECT 'MERCHANT_PAYABLES', merchant::text, currency, 1 \
             FROM generate_series(1, 50) merchant, unnest(ARRAY['KRW', 'USD']) currency",
        )
        .await;

    let hundred = books.read().await;

    assert_eq!(hundred["scope"], "MERCHANT_ONLY");
    assert_eq!(hundred["merchantDifferenceCount"], 100);
    assert_eq!(hundred["merchantsDiffering"].as_array().unwrap().len(), 50);
    assert_eq!(
        hundred["merchantDifferences"].as_array().unwrap().len(),
        100
    );
    assert_eq!(books.rows_kept(&hundred).await, 100);
    assert_kept_as_answered(&books, &hundred).await;

    sqlx::query(
        "INSERT INTO account_balance (account_type, account_owner, currency, booked) \
         VALUES ('MERCHANT_PAYABLES', '51', 'USD', 1)",
    )
    .execute(books.database.pool())
    .await
    .unwrap();
    let more = books.read().await;

    assert_eq!(
        scope_of(&more),
        json!({
            "scope": "GLOBAL",
            "merchantOverflow": true,
            "merchantDifferenceCount": 101,
            "merchantsDiffering": [],
            "merchantDifferences": [],
        })
    );
    assert_eq!(books.rows_kept(&more).await, 0);
    assert_kept_as_answered(&books, &more).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_difference_not_provably_of_one_merchant_makes_the_run_global() {
    let books = Books::start().await;
    for (case, rows) in [
        (
            "an owner that is no merchant number",
            "INSERT INTO account_balance (account_type, account_owner, currency, booked) VALUES \
             ('MERCHANT_PAYABLES', '9', 'KRW', 300), ('MERCHANT_PAYABLES', '007', 'KRW', 1)",
        ),
        (
            "an owner that is not a number",
            "INSERT INTO account_balance (account_type, account_owner, currency, booked) VALUES \
             ('MERCHANT_PAYABLES', 'nine', 'KRW', 1)",
        ),
        (
            "a balance row of another account type",
            "INSERT INTO account_balance (account_type, account_owner, currency, booked) VALUES \
             ('MERCHANT_PAYABLES', '9', 'KRW', 300), ('FEE_REVENUE', '9', 'KRW', 1)",
        ),
        (
            "a hold without a balance row",
            "INSERT INTO ledger_hold (hold_key, account_type, account_owner, currency, authorized, counter_lines, expires_at, opened_by) \
             VALUES ('hold-of-the-merchant', 'MERCHANT_PAYABLES', '9', 'KRW', 50, '[]', now() + interval '1 hour', 'test')",
        ),
        (
            "another gating finding beside a merchant",
            "INSERT INTO account_balance (account_type, account_owner, currency, booked) VALUES \
             ('MERCHANT_PAYABLES', '9', 'KRW', 300); \
             INSERT INTO wallet (balance, membership_id, aggregate_identifier, reserved, currency) VALUES \
             (500, 7, 'wallet-7', 0, 'KRW')",
        ),
    ] {
        books.holding(rows).await;

        let read = books.read().await;

        assert_eq!(read["result"], "MISMATCH", "{case}");
        assert_eq!(read["scope"], "GLOBAL", "{case}");
        assert_eq!(read["merchantOverflow"], false, "{case}");
        assert_eq!(read["merchantsDiffering"], json!([]), "{case}");
        assert_eq!(books.rows_kept(&read).await, 0, "{case}");
        assert_kept_as_answered(&books, &read).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_of_the_previous_algorithm_is_shown_without_a_scope() {
    let books = Books::start().await;
    sqlx::raw_sql(
        "INSERT INTO ledger_reconciliation_run (reason, algorithm_version, instance, outcome, result, \
           started_at, deadline_at, read_at, snapshot_xmin, ended_at, entries_counted, lines_counted, \
           wallet_balances, bank_claims) \
         VALUES ('ON_DEMAND', 2, 'previous', 'COMPLETED', 'MISMATCH', now(), now() + interval '8 seconds', \
           now(), 1, now(), 1, 2, 0, 0)",
    )
    .execute(books.database.pool())
    .await
    .unwrap();

    let kept = books.get("/ledger/reconciliation/runs/1").await;

    assert_eq!(kept["algorithmVersion"], 2);
    assert_eq!(kept.get("scope"), None);
    assert_eq!(kept.get("merchantsDiffering"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_completed_run_of_algorithm_3_cannot_be_kept_without_its_scope() {
    let books = Books::start().await;

    let refused = sqlx::raw_sql(
        "INSERT INTO ledger_reconciliation_run (reason, algorithm_version, instance, outcome, result, \
           started_at, deadline_at, read_at, snapshot_xmin, ended_at, entries_counted, lines_counted, \
           wallet_balances, bank_claims) \
         VALUES ('ON_DEMAND', 3, 'unscoped', 'COMPLETED', 'PASS', now(), now() + interval '8 seconds', \
           now(), 1, now(), 1, 2, 0, 0)",
    )
    .execute(books.database.pool())
    .await;
    let contradicting = sqlx::raw_sql(
        "INSERT INTO ledger_reconciliation_run (reason, algorithm_version, instance, outcome, result, \
           started_at, deadline_at, read_at, snapshot_xmin, ended_at, entries_counted, lines_counted, \
           wallet_balances, bank_claims, scope, merchant_overflow, merchant_differences) \
         VALUES ('ON_DEMAND', 3, 'contradicting', 'COMPLETED', 'MISMATCH', now(), now() + interval '8 seconds', \
           now(), 1, now(), 1, 2, 0, 0, 'CLEAN', false, 0)",
    )
    .execute(books.database.pool())
    .await;

    assert!(refused.is_err());
    assert!(contradicting.is_err());
}

fn sold(entries: u64, merchants: u64) -> String {
    format!(
        "SET statement_timeout = 0; \
         INSERT INTO ledger_entry (entry_key, recorded_at) \
           SELECT 'sale-' || n, now() FROM generate_series(1, {entries}) n; \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
           SELECT 'sale-' || n, side.account_type, \
             CASE WHEN side.account_type = 'BANK' THEN '' ELSE (1 + n % {merchants})::text END, \
             side.amount, 'KRW' \
           FROM generate_series(1, {entries}) n, (VALUES ('BANK', 1), ('MERCHANT_PAYABLES', -1)) \
             side (account_type, amount); \
         INSERT INTO account_balance (account_type, account_owner, currency, booked) \
           SELECT account_type, account_owner, currency, -sum(amount) FROM ledger_line \
           WHERE account_type = 'MERCHANT_PAYABLES' \
           GROUP BY account_type, account_owner, currency; \
         ANALYZE; \
         RESET statement_timeout"
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_ledger_is_reconciled_within_the_time_of_a_read_and_the_merchants_that_differ_set_the_scope()
 {
    let entries: u64 = asked("RECONCILED_ENTRIES", 10_000);
    let merchants: u64 = asked("RECONCILED_MERCHANTS", 1000);
    let budget = Duration::from_secs(asked(
        "RECONCILIATION_BUDGET_SECONDS",
        ON_DEMAND_RECONCILIATION_BUDGET.as_secs(),
    ));
    let books = Books::answering_within(budget).await;
    let began = std::time::Instant::now();
    books
        .holding(Box::leak(sold(entries, merchants).into_boxed_str()))
        .await;
    println!(
        "measured ledger: entries={entries} merchants={merchants} filled_in={:.1}s",
        began.elapsed().as_secs_f64()
    );
    let mut differing = 0;
    for (differ, scope) in [
        (0, "CLEAN"),
        (1, "MERCHANT_ONLY"),
        (100, "MERCHANT_ONLY"),
        (101, "GLOBAL"),
    ] {
        sqlx::query(
            "UPDATE account_balance SET booked = booked + 1 WHERE account_type = 'MERCHANT_PAYABLES' \
             AND account_owner::bigint > $1 AND account_owner::bigint <= $2",
        )
        .bind(differing)
        .bind(differ)
        .execute(books._postgres.owner().await.pool())
        .await
        .unwrap();
        differing = differ;
        let began = std::time::Instant::now();
        let read = books.read().await;
        let answered = began.elapsed();
        let run: f64 = sqlx::query_scalar(
            "SELECT extract(epoch FROM ended_at - started_at)::float8 FROM ledger_reconciliation_run \
             WHERE run_id = $1",
        )
        .bind(read["runId"].as_i64().unwrap())
        .fetch_one(books.database.pool())
        .await
        .unwrap();
        println!(
            "measured reconciliation: entries={entries} differing={differ} scope={} result={} \
             run={run:.3}s answered_in={:.3}s",
            read["scope"],
            read["result"],
            answered.as_secs_f64()
        );
        assert_eq!(read["scope"], scope, "{read}");
        assert_eq!(read["merchantDifferenceCount"], differ, "{read}");
    }
}

const STATEMENTS_OF_A_READING: [(&str, &str); 9] = [
    ("debits", "sum(amount)::bigint AS total"),
    ("open_items", "AS oldest FROM"),
    ("wallets_differing", "AS ledger_balance FROM wallets"),
    ("wallet_balances", "coalesce(sum(balance)"),
    ("bank_claims", "FROM bank_claim WHERE status IN"),
    ("unbalanced_entries", "WITH unbalanced AS"),
    ("entries", "WITH empty AS MATERIALIZED"),
    ("account_balances_differing", "AS of_a_merchant"),
    ("reserved_differing", "AS open_holds FROM wallets"),
];

const USED_IN_ONE_TRANSACTION: u64 = 1_000_000;

const USED_ENTRIES: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) \
  SELECT 'used-' || n, now() FROM generate_series($1::bigint, $2::bigint - 1) n";

const USED_LINES: &str = "\
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
  SELECT 'used-' || n, side.account_type, \
    CASE side.owner WHEN 'MEMBER' THEN (1 + (n / 4) % $3::bigint)::text \
      WHEN 'MERCHANT' THEN (1 + (n / 4) % $4::bigint)::text \
      WHEN 'ENTRY' THEN 'used-' || (n / 4) ELSE '' END, \
    side.amount, 'KRW' \
  FROM generate_series($1::bigint, $2::bigint - 1) n JOIN (VALUES \
    (0, 'DIRECT_TOP_UP_CLEARING', 'ENTRY', 4), (0, 'WALLET', 'MEMBER', -4), \
    (1, 'BANK', '', 4), (1, 'DIRECT_TOP_UP_CLEARING', 'ENTRY', -4), \
    (2, 'WALLET', 'MEMBER', 1), (2, 'MERCHANT_PAYABLES', 'MERCHANT', -1), \
    (3, 'WALLET', 'MEMBER', 1), (3, 'MERCHANT_PAYABLES', 'MERCHANT', -1)) \
    side (place, account_type, owner, amount) ON side.place = n % 4";

const BOOKED_AS_THE_LEDGER_SAYS: &str = "\
SET statement_timeout = 0; \
INSERT INTO account_balance (account_type, account_owner, currency, booked) \
  SELECT account_type, account_owner, currency, -sum(amount) FROM ledger_line \
  WHERE account_type = 'MERCHANT_PAYABLES' \
  GROUP BY account_type, account_owner, currency; \
INSERT INTO wallet (membership_id, balance, aggregate_identifier) \
  SELECT account_owner::bigint, -sum(amount), '' FROM ledger_line \
  WHERE account_type = 'WALLET' GROUP BY account_owner; \
ANALYZE; \
RESET statement_timeout";

const PAID_FROM_A_WALLET: &str = "\
WITH entry AS ( \
    INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('beside-' || $1, now()) RETURNING entry_key \
), lines AS ( \
    INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
    SELECT entry_key, side.account_type, side.owner, side.amount, 'KRW' \
    FROM entry, (VALUES ('WALLET', $2::text, 1), ('MERCHANT_PAYABLES', $3::text, -1)) \
      side (account_type, owner, amount) \
), paid AS ( \
    UPDATE wallet SET balance = balance - 1 WHERE membership_id = $2::bigint \
) \
UPDATE account_balance SET booked = booked + 1 \
WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $3::text";

async fn used(
    connection: &mut sqlx::PgConnection,
    entries: std::ops::Range<u64>,
    wallets: u64,
    merchants: u64,
) {
    for from in entries.clone().step_by(USED_IN_ONE_TRANSACTION as usize) {
        let until = entries.end.min(from + USED_IN_ONE_TRANSACTION);
        for (used, owners) in [
            (USED_ENTRIES, None),
            (USED_LINES, Some((wallets, merchants))),
        ] {
            let filled = sqlx::query(used).bind(from as i64).bind(until as i64);
            let filled = match owners {
                Some((wallets, merchants)) => filled.bind(wallets as i64).bind(merchants as i64),
                None => filled,
            };
            filled.execute(&mut *connection).await.unwrap();
        }
    }
}

async fn paying(pool: sqlx::PgPool, a_second: u64, wallets: u64, merchants: u64) {
    let mut every = tokio::time::interval(Duration::from_micros(1_000_000 / a_second));
    for paid in 0..=u64::MAX {
        every.tick().await;
        sqlx::query(PAID_FROM_A_WALLET)
            .bind(paid.to_string())
            .bind((1 + paid % wallets).to_string())
            .bind((1 + paid % merchants).to_string())
            .execute(&pool)
            .await
            .unwrap();
    }
}

async fn stopped_while_it_paid(payer: tokio::task::JoinHandle<()>) {
    payer.abort();
    let ended = payer
        .await
        .expect_err("the payments go on until they are stopped");
    assert!(ended.is_cancelled(), "a payment failed: {ended}");
}

fn at_rank(sorted: &[f64], rank: f64) -> f64 {
    let place = (rank * sorted.len() as f64).ceil() as usize;
    sorted[place.clamp(1, sorted.len()) - 1]
}

fn spread(mut seconds: Vec<f64>) -> String {
    seconds.sort_by(f64::total_cmp);
    format!(
        "n={} p50={:.3}s p99={:.3}s max={:.3}s",
        seconds.len(),
        at_rank(&seconds, 0.50),
        at_rank(&seconds, 0.99),
        at_rank(&seconds, 1.0)
    )
}

async fn the_sum_of_that_reading_serves_no_other(owner: &Database, read: &Value) {
    let until = std::time::Instant::now() + Duration::from_secs(120);
    while sqlx::query(
        "UPDATE ledger_kept_sum SET algorithm_version = algorithm_version + 1 WHERE run_id = $1",
    )
    .bind(read["runId"].as_i64().unwrap())
    .execute(owner.pool())
    .await
    .unwrap()
    .rows_affected()
        == 0
    {
        assert!(
            std::time::Instant::now() < until,
            "the reading wrote no sum"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_statements_of_a_reading_of_a_large_ledger_are_timed_alone_and_beside_payments() {
    let entries: u64 = asked("RECONCILED_ENTRIES", 10_000);
    let wallets: u64 = asked("RECONCILED_WALLETS", 100);
    let merchants: u64 = asked("RECONCILED_MERCHANTS", 100);
    let reads: usize = asked("RECONCILED_READS", 3);
    let payments_a_second: u64 = asked("RECONCILED_PAYMENTS_A_SECOND", 50);
    let budget = Duration::from_secs(asked(
        "RECONCILIATION_BUDGET_SECONDS",
        ON_DEMAND_RECONCILIATION_BUDGET.as_secs(),
    ));
    let waited_for = AskedReads {
        caller_deadline: budget + ASKED_AT_ONCE.headroom + ASKED_AT_ONCE.headroom,
        ..ASKED_AT_ONCE
    };
    let books = Books::on(
        Postgres::start_with_statements_timed().await,
        budget,
        waited_for,
    )
    .await;
    let owner = books._postgres.owner().await;
    let began = std::time::Instant::now();
    let mut filling = owner.pool().acquire().await.unwrap();
    sqlx::raw_sql("SET statement_timeout = 0")
        .execute(&mut *filling)
        .await
        .unwrap();
    used(&mut filling, 0..entries, wallets, merchants).await;
    sqlx::raw_sql("RESET statement_timeout")
        .execute(&mut *filling)
        .await
        .unwrap();
    drop(filling);
    books.holding(BOOKED_AS_THE_LEDGER_SAYS).await;
    let (lines, megabytes): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM ledger_line), \
           (pg_total_relation_size('ledger_line') + pg_total_relation_size('ledger_entry')) / 1048576",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    println!(
        "measured ledger: entries={entries} lines={lines} wallets={wallets} merchants={merchants} \
         megabytes={megabytes} filled_in={:.1}s",
        began.elapsed().as_secs_f64()
    );
    for beside in [0, payments_a_second] {
        let paying = (beside > 0)
            .then(|| tokio::spawn(paying(owner.pool().clone(), beside, wallets, merchants)));
        let mut runs = Vec::new();
        let mut answers = Vec::new();
        let mut statements = vec![Vec::new(); STATEMENTS_OF_A_READING.len()];
        for _ in 0..reads {
            sqlx::query("SELECT pg_stat_statements_reset()")
                .execute(owner.pool())
                .await
                .unwrap();
            let began = std::time::Instant::now();
            let read = books.read().await;
            answers.push(began.elapsed().as_secs_f64());
            assert_eq!(read["result"], "PASS", "{read}");
            assert_eq!(read["scope"], "CLEAN", "{read}");
            runs.push(
                sqlx::query_scalar::<_, f64>(
                    "SELECT extract(epoch FROM ended_at - started_at)::float8 \
                     FROM ledger_reconciliation_run WHERE run_id = $1",
                )
                .bind(read["runId"].as_i64().unwrap())
                .fetch_one(books.database.pool())
                .await
                .unwrap(),
            );
            for (place, (name, part)) in STATEMENTS_OF_A_READING.iter().enumerate() {
                let (calls, seconds): (i64, f64) = sqlx::query_as(
                    "SELECT coalesce(sum(calls), 0)::bigint, \
                       coalesce(sum(total_exec_time), 0)::float8 / 1000 \
                     FROM pg_stat_statements WHERE position($1 in query) > 0 \
                       AND position('pg_stat_statements' in query) = 0",
                )
                .bind(part)
                .fetch_one(owner.pool())
                .await
                .unwrap();
                assert_eq!(calls, 1, "{name}");
                statements[place].push(seconds);
            }
            the_sum_of_that_reading_serves_no_other(&owner, &read).await;
        }
        let written = match paying {
            Some(paying) => {
                stopped_while_it_paid(paying).await;
                sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM ledger_entry WHERE entry_key LIKE 'beside-%'",
                )
                .fetch_one(owner.pool())
                .await
                .unwrap()
            }
            None => 0,
        };
        println!(
            "measured reading: entries={entries} payments_a_second={beside} payments_written={written} \
             run: {} answered: {}",
            spread(runs),
            spread(answers)
        );
        for ((name, _), seconds) in STATEMENTS_OF_A_READING.iter().zip(statements) {
            println!(
                "measured statement: entries={entries} payments_a_second={beside} {name}: {}",
                spread(seconds)
            );
        }
    }
}
