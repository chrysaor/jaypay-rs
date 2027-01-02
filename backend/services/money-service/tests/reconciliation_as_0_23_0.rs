mod support;

use std::time::Duration;

use jaypay_common::metrics::Metrics;
use money_service::{
    adapter::{
        metrics::{LedgerGauges, ReconciliationMetrics},
        reconciliation::{PgReconciliations, reconciliation_pool},
    },
    application::ReconciliationBooks,
};
use sqlx::{Connection, PgConnection, Row};
use support::Postgres;
use time::OffsetDateTime;

const SLOT_CLAIMED: &str = "\
INSERT INTO ledger_reconciliation_run (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at) \
SELECT 'SCHEDULED', date_bin(make_interval(secs => $1), clock_timestamp(), timestamptz 'epoch'), $2, $3, 'RUNNING', \
  clock_timestamp(), clock_timestamp() + make_interval(secs => $4) \
ON CONFLICT (slot) WHERE reason = 'SCHEDULED' DO NOTHING \
RETURNING run_id";

const STARTED: &str = "\
INSERT INTO ledger_reconciliation_run \
  (reason, algorithm_version, instance, outcome, started_at, deadline_at) \
VALUES ('ON_DEMAND', $1, $2, 'RUNNING', clock_timestamp(), clock_timestamp() + make_interval(secs => $3)) \
RETURNING run_id";

const COMPLETED: &str = "\
UPDATE ledger_reconciliation_run SET outcome = 'COMPLETED', result = $2, read_at = $3, snapshot_xmin = $4, \
  ended_at = greatest(clock_timestamp(), started_at), entries_counted = $5, lines_counted = $6, wallet_balances = $7, bank_claims = $8, \
  scope = $9, merchant_overflow = $10, merchant_differences = $11, \
  observed_incarnation = $12, observed_revision = $13 \
WHERE run_id = $1 AND outcome = 'RUNNING' AND clock_timestamp() <= deadline_at";

const FOUND: &str = "\
INSERT INTO ledger_reconciliation_finding (run_id, invariant, currency, gating, counted, amount, sample) \
VALUES ($1, $2, $3, $4, $5, $6, $7)";

const MERCHANTS_DIFFERING: &str = "\
INSERT INTO ledger_reconciliation_merchant_difference (run_id, merchant_id, currency, booked, ledger_balance, reserved, open_holds) \
SELECT $1, * FROM unnest($2::bigint[], $3::text[], $4::bigint[], $5::bigint[], $6::bigint[], $7::bigint[])";

const TOTALLED: &str = "\
INSERT INTO ledger_reconciliation_total (run_id, account_type, currency, total, lines, open_items, oldest_item_age_seconds) \
SELECT $1, * FROM unnest($2::text[], $3::text[], $4::bigint[], $5::bigint[], $6::bigint[], $7::bigint[])";

const RUN_KEPT: &str = "\
SELECT run_id, reason, slot, algorithm_version, instance, outcome, result, started_at, \
  deadline_at, read_at, snapshot_xmin, ended_at, entries_counted, lines_counted, failure, \
  scope, merchant_overflow, merchant_differences \
FROM ledger_reconciliation_run WHERE run_id = $1";

const LATEST_COMPLETED: &str = "\
SELECT run_id, ended_at, entries_counted, lines_counted, wallet_balances::bigint AS wallet_balances, \
  bank_claims::bigint AS bank_claims \
FROM ledger_reconciliation_run WHERE outcome = 'COMPLETED' ORDER BY read_at DESC, run_id DESC LIMIT 1";

const WHAT_0_23_0_DOES_NOT_WRITE: &str = "\
SELECT num_nulls(run.built_on_kept_sum_id, run.increment_lines, run.tail_lines, run.sums_agree, \
  total.kept_total, total.kept_lines)::bigint \
FROM ledger_reconciliation_run run JOIN ledger_reconciliation_total total USING (run_id) WHERE run_id = $1";

async fn completed_as_0_23_0(connection: &mut PgConnection, run: i64, result: &str, scope: &str) {
    let completed = sqlx::query(COMPLETED)
        .bind(run)
        .bind(result)
        .bind(OffsetDateTime::now_utc())
        .bind(900_i64)
        .bind(2_i64)
        .bind(4_i64)
        .bind(500_i64)
        .bind(0_i64)
        .bind(scope)
        .bind(false)
        .bind(1)
        .bind(None::<uuid::Uuid>)
        .bind(None::<i64>)
        .execute(&mut *connection)
        .await
        .unwrap();
    assert_eq!(completed.rows_affected(), 1);
}

async fn kept_as_0_23_0_keeps_it(connection: &mut PgConnection, run: i64) {
    completed_as_0_23_0(connection, run, "MISMATCH", "MERCHANT_ONLY").await;
    sqlx::query(FOUND)
        .bind(run)
        .bind("ACCOUNT_BALANCE_DIFFERS")
        .bind("KRW")
        .bind(true)
        .bind(1_i64)
        .bind(None::<i64>)
        .bind(vec!["42"])
        .execute(&mut *connection)
        .await
        .unwrap();
    sqlx::query(MERCHANTS_DIFFERING)
        .bind(run)
        .bind(vec![42_i64])
        .bind(vec!["KRW"])
        .bind(vec![100_i64])
        .bind(vec![90_i64])
        .bind(vec![0_i64])
        .bind(vec![0_i64])
        .execute(&mut *connection)
        .await
        .unwrap();
    sqlx::query(TOTALLED)
        .bind(run)
        .bind(vec!["BANK"])
        .bind(vec!["KRW"])
        .bind(vec![500_i64])
        .bind(vec![4_i64])
        .bind(vec![0_i64])
        .bind(vec![None::<i64>])
        .execute(connection)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_statements_of_0_23_0_keep_and_read_a_reading_and_leave_the_kept_sum_empty() {
    let postgres = Postgres::start().await;
    let mut service = PgConnection::connect(&postgres.url).await.unwrap();
    let scheduled: i64 = sqlx::query_scalar(SLOT_CLAIMED)
        .bind(60.0)
        .bind(3)
        .bind("of-0-23-0")
        .bind(25.0)
        .fetch_one(&mut service)
        .await
        .unwrap();
    let asked: i64 = sqlx::query_scalar(STARTED)
        .bind(3)
        .bind("of-0-23-0")
        .bind(8.0)
        .fetch_one(&mut service)
        .await
        .unwrap();

    for run in [scheduled, asked] {
        kept_as_0_23_0_keeps_it(&mut service, run).await;

        let empty: i64 = sqlx::query_scalar(WHAT_0_23_0_DOES_NOT_WRITE)
            .bind(run)
            .fetch_one(&mut service)
            .await
            .unwrap();
        assert_eq!(empty, 6);
        let kept = sqlx::query(RUN_KEPT)
            .bind(run)
            .fetch_one(&mut service)
            .await
            .unwrap();
        assert_eq!(kept.get::<String, _>("outcome"), "COMPLETED");
    }
    let latest = sqlx::query(LATEST_COMPLETED)
        .fetch_one(&mut service)
        .await
        .unwrap();
    assert_eq!(latest.get::<i64, _>("run_id"), asked);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_reading_of_0_23_0_leaves_one_chain_of_sums_and_a_mismatch_of_it_starts_another() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    let metrics = Metrics::default();
    let store = PgReconciliations::new(
        database.pool().clone(),
        reconciliation_pool(&database, 1),
        "of-0-24-0",
        LedgerGauges::new(&metrics),
        ReconciliationMetrics::new(&metrics),
        support::business_zone(),
    );
    let mut service = PgConnection::connect(&postgres.url).await.unwrap();
    let mut seconds = 3600;
    for (place, of_0_23_0_finds, roots) in
        [(0, false, 1), (1, false, 1), (2, true, 1), (3, false, 2)]
    {
        let entry = format!("of-{place}");
        sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
            .bind(&entry)
            .execute(&mut service)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             VALUES ($1, 'BANK', '', 5), ($1, 'ADJUSTMENTS', '', -5)",
        )
        .bind(&entry)
        .execute(&mut service)
        .await
        .unwrap();
        let claim = loop {
            seconds += 1;
            let claimed = store
                .claim_slot(Duration::from_secs(seconds), Duration::from_secs(20))
                .await
                .unwrap();
            if let Some(claim) = claimed {
                break claim;
            }
        };
        let read = store.read(&claim).await.unwrap();
        store.finish(&claim, &read).await.unwrap();
        store.keep_the_sum(read).await;
        let of_0_23_0: i64 = sqlx::query_scalar(STARTED)
            .bind(3)
            .bind("of-0-23-0")
            .bind(8.0)
            .fetch_one(&mut service)
            .await
            .unwrap();
        if of_0_23_0_finds {
            kept_as_0_23_0_keeps_it(&mut service, of_0_23_0).await;
        } else {
            completed_as_0_23_0(&mut service, of_0_23_0, "PASS", "CLEAN").await;
        }

        let chain: (i64, i64, bool) = sqlx::query_as(
            "SELECT count(*), count(*) FILTER (WHERE built_on_kept_sum_id IS NULL), \
               NOT EXISTS (SELECT 1 FROM ledger_reconciliation_run WHERE NOT sums_agree) FROM ledger_kept_sum",
        )
        .fetch_one(&mut service)
        .await
        .unwrap();
        assert_eq!(chain, (place + 1, roots, true));
    }
}
