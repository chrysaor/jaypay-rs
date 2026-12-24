mod support;

use money_service::adapter::persistence::migrations;
use sqlx::{Connection, PgConnection};
use support::{Money, Postgres};

const BEFORE_THE_STARTS_WERE_COUNTED: i64 = 78;
const A_START_AND_A_PIN_OF_BEFORE: &str = "\
SET session_replication_role = replica; \
INSERT INTO cash_genesis (account, currency, source, statement_day, revision, document, digest, \
  bank_close, listed_at, basis_id, ledger_cut_off, ledger_watermark, ledger_balance, walk_from) \
VALUES ('settlement', 'KRW', 'pretend-bank', '2026-01-10', 1, 'the start', sha256('start'), 1000, \
  now(), 1, now(), '5'::xid8, 1000, '5'::xid8); \
INSERT INTO cash_statement_pin (account, currency, statement_day, revision, source, document, digest, \
  opening_balance, closing_balance, line_count, listed_at) \
VALUES ('settlement', 'KRW', '2026-01-11', 1, 'pretend-bank', 'the day after', sha256('after'), 1000, \
  1200, 2, now()); \
UPDATE cash_pass SET incomplete_reason = 'LEDGER_WENT_BACK', incomplete_since = now(); \
SET session_replication_role = origin";

#[tokio::test]
async fn the_start_and_the_pins_kept_before_the_starts_were_counted_are_of_the_first_start() {
    let postgres = Postgres::start_unmigrated().await;
    let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
    postgres
        .migrations()
        .run_to(BEFORE_THE_STARTS_WERE_COUNTED, &mut owner)
        .await
        .unwrap();
    sqlx::raw_sql(A_START_AND_A_PIN_OF_BEFORE)
        .execute(&mut owner)
        .await
        .unwrap();

    postgres.migrations().run(&mut owner).await.unwrap();

    let kept: (i32, bool, i32, String) = sqlx::query_as(
        "SELECT genesis.generation, num_nulls(genesis.request_id, genesis.staff, genesis.reason_code, \
           genesis.reason, genesis.reference, genesis.stopped_for, genesis.stopped_day, \
           genesis.stopped_document) = 8, pin.generation, pass.incomplete_reason \
         FROM cash_genesis genesis, cash_statement_pin pin, cash_pass pass",
    )
    .fetch_one(&mut owner)
    .await
    .unwrap();
    assert_eq!(kept, (1, true, 1, "LEDGER_WENT_BACK".to_owned()));
    let defaults: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.columns WHERE column_name = 'generation' \
         AND table_name IN ('cash_genesis', 'cash_statement_pin') AND column_default IS NOT NULL",
    )
    .fetch_one(&mut owner)
    .await
    .unwrap();
    assert_eq!(defaults, 0);
    let unproven: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_constraint WHERE NOT convalidated \
         AND conrelid IN ('cash_genesis'::regclass, 'cash_statement_pin'::regclass, 'cash_pass'::regclass)",
    )
    .fetch_one(&mut owner)
    .await
    .unwrap();
    assert_eq!(unproven, 0);
}

#[tokio::test]
async fn a_member_has_one_wallet_whose_balance_never_goes_below_zero() {
    let money = Money::start().await;
    let pool = money.database.pool();
    sqlx::query(
        "INSERT INTO wallet (membership_id, balance, aggregate_identifier) VALUES (7, 0, '')",
    )
    .execute(pool)
    .await
    .unwrap();

    let second = sqlx::query(
        "INSERT INTO wallet (membership_id, balance, aggregate_identifier) VALUES (7, 0, 'other')",
    )
    .execute(pool)
    .await;
    let negative = sqlx::query("UPDATE wallet SET balance = -1 WHERE membership_id = 7")
        .execute(pool)
        .await;
    let zero_line = sqlx::raw_sql(
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('zero', now()); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ('zero', 'BANK', '', 0)",
    )
    .execute(pool)
    .await;

    assert!(
        second
            .unwrap_err()
            .to_string()
            .contains("wallet_membership_id_key")
    );
    assert!(
        negative
            .unwrap_err()
            .to_string()
            .contains("wallet_balance_not_negative")
    );
    assert!(
        zero_line
            .unwrap_err()
            .to_string()
            .contains("ledger_line_amount_not_zero")
    );
}

#[tokio::test]
async fn an_empty_database_gets_the_tables_the_service_uses_and_no_others() {
    let postgres = Postgres::start_unmigrated().await;
    let database = postgres.owner().await;

    database.migrate(migrations()).await.unwrap();
    database.migrate(migrations()).await.unwrap();

    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables WHERE table_schema = 'public' ORDER BY 1",
    )
    .fetch_all(database.pool())
    .await
    .unwrap();
    assert_eq!(
        tables,
        [
            "_sqlx_migrations",
            "account_balance",
            "account_balance_recount",
            "approval_decision",
            "approval_request",
            "bank_balance_accepted_basis",
            "bank_balance_checkpoint",
            "bank_balance_checkpoint_activation",
            "bank_balance_checkpoint_candidate",
            "bank_balance_checkpoint_repair",
            "bank_balance_checkpoint_repair_read",
            "bank_balance_checkpoint_replacement",
            "bank_balance_checkpoint_request",
            "bank_balance_checkpoint_restart",
            "bank_balance_checkpoint_state",
            "bank_balance_checkpoint_verification",
            "bank_balance_comparison",
            "bank_balance_comparison_revision",
            "bank_balance_coverage_obligation",
            "bank_balance_difference",
            "bank_balance_difference_change",
            "bank_balance_generation",
            "bank_balance_integrity_event",
            "bank_balance_integrity_event_batch",
            "bank_balance_integrity_finding",
            "bank_balance_late_entry_check",
            "bank_balance_observation",
            "bank_balance_recount_work",
            "bank_balance_revision_work",
            "bank_balance_sum_verification",
            "bank_claim",
            "cash_allocation",
            "cash_allocation_bank",
            "cash_genesis",
            "cash_item",
            "cash_pass",
            "cash_statement_pin",
            "cash_statement_taken",
            "entry_not_posted",
            "expected_cash_movement",
            "ledger_adjustment",
            "ledger_adjustment_request",
            "ledger_command",
            "ledger_entry",
            "ledger_fact",
            "ledger_hold",
            "ledger_line",
            "ledger_reconciliation_finding",
            "ledger_reconciliation_merchant_difference",
            "ledger_reconciliation_run",
            "ledger_reconciliation_total",
            "ledger_top_up_opened",
            "outlast_deadline",
            "outlast_event",
            "outlast_inbox",
            "outlast_outbox",
            "outlast_projection",
            "outlast_saga",
            "payment_refund",
            "payout_block",
            "payout_block_event",
            "payout_budget_limit",
            "payout_cancellation",
            "payout_control",
            "payout_control_activation",
            "payout_control_command",
            "payout_evidence_hold",
            "payout_movement",
            "payout_obligation",
            "payout_obligation_unproven",
            "payout_reservation",
            "payout_return",
            "refund_line_authority",
            "refund_line_unproven",
            "review_action",
            "staff_alone_action",
            "top_up_admission",
            "top_up_retirement",
            "wallet",
            "wallet_change",
            "wallet_recharged_set_aside",
            "wallet_reserved_recount",
        ]
    );
}
