mod support;

use money_service::adapter::persistence::migrations;
use support::{Money, Postgres};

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
            "cash_bridge_result",
            "cash_genesis",
            "cash_internal_pair",
            "cash_item",
            "cash_pass",
            "cash_statement_pin",
            "cash_statement_taken",
            "entry_not_posted",
            "expected_cash_movement",
            "ledger_account_sum",
            "ledger_adjustment",
            "ledger_adjustment_request",
            "ledger_command",
            "ledger_entry",
            "ledger_fact",
            "ledger_hold",
            "ledger_kept_sum",
            "ledger_line",
            "ledger_reconciliation_finding",
            "ledger_reconciliation_merchant_difference",
            "ledger_reconciliation_run",
            "ledger_reconciliation_total",
            "ledger_seal",
            "ledger_top_up_opened",
            "merchant_receivable_check",
            "merchant_receivable_posting",
            "merchant_receivable_request",
            "outlast_deadline",
            "outlast_event",
            "outlast_inbox",
            "outlast_outbox",
            "outlast_projection",
            "outlast_saga",
            "payment_refund",
            "payout_batch",
            "payout_batch_draft",
            "payout_batch_evidence",
            "payout_batch_hold_release",
            "payout_batch_input",
            "payout_batch_item",
            "payout_batch_limit_receipt",
            "payout_batch_limit_request",
            "payout_batch_recheck",
            "payout_batch_reservation",
            "payout_batch_wait",
            "payout_batch_work",
            "payout_block",
            "payout_block_event",
            "payout_budget_limit",
            "payout_cancellation",
            "payout_control",
            "payout_control_activation",
            "payout_control_command",
            "payout_evidence_hold",
            "payout_limit_of_one_merchant",
            "payout_merchant_limit",
            "payout_merchant_limit_change",
            "payout_movement",
            "payout_obligation",
            "payout_obligation_unproven",
            "payout_reservation",
            "payout_return",
            "payout_total_limit",
            "payout_usage",
            "refund_line_unproven",
            "review_action",
            "scheduled_job",
            "scheduled_job_change",
            "scheduled_job_run",
            "staff_alone_action",
            "top_up_retirement",
            "wallet",
            "wallet_change",
            "wallet_reserved_recount",
        ]
    );
}

const BEFORE_THE_ITEMS_WERE_KEYED: i64 = 79;
const ITEMS_OF_BEFORE: &str = "\
SET session_replication_role = replica; \
INSERT INTO wallet_change (request_id, membership_id, change_type, status, amount, refunded_request_id, \
  requested_at) \
VALUES ('refund-41', 7, 'INCREASE', 'SUCCEEDED', 500, 'remittance-41-decrease', now()), \
  ('refund-w', 7, 'INCREASE', 'SUCCEEDED', 500, 'withdrawal-w', now()); \
INSERT INTO ledger_entry (entry_key, recorded_at) \
SELECT entry_key, now() FROM unnest(ARRAY['held:a', 'a-released', 'a', 'remittance-41-decrease', \
  'remittance-41-increase', 'refund-41', 'refund-w', 'payout:12', 'held:b']) AS entry_key; \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
SELECT entry_key, 'BANK', '', 500, 'KRW' FROM ledger_entry \
  WHERE entry_key NOT LIKE 'opening:%'; \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
VALUES ('held:a', 'RECHARGE_SUSPENSE', 'a', -500, 'KRW'), \
  ('a-released', 'RECHARGE_SUSPENSE', 'a', -500, 'KRW'), \
  ('held:b', 'RECHARGE_SUSPENSE', '', -500, 'KRW'); \
INSERT INTO cash_item (account, currency, side, line_id, entry_key, request_id, amount, occurred_at, \
  first_day, state) \
SELECT 'settlement', 'KRW', 'LEDGER', line_id, entry_key, 'asked', amount, now(), '2026-01-11', 'UNMATCHED' \
FROM ledger_line WHERE account_type = 'BANK' AND entry_key NOT LIKE 'opening:%'; \
INSERT INTO cash_item (account, currency, side, transaction_number, statement_day, statement_revision, \
  request_id, amount, occurred_at, first_day, state) \
SELECT 'settlement', 'KRW', 'BANK', number, '2026-01-11', 1, request_id, 500, now(), '2026-01-11', 'UNMATCHED' \
FROM unnest(ARRAY['recharge-x', 'recharge-x-refund', 'recharge-', 'recharge--refund', 'payout-12']) \
  WITH ORDINALITY AS line (request_id, number); \
INSERT INTO payout_obligation (payment_id, debit_request_id, entry_key, merchant_id, owed, \
  offset_kept, sent, provenance) \
VALUES (12, 'payment-12-decrease', 'payout:12', 5, 500, 0, 500, 'VERIFIED_LEGACY'); \
SET session_replication_role = origin";

#[tokio::test]
async fn the_items_kept_before_they_were_keyed_stay_as_they_were() {
    let postgres = Postgres::start_unmigrated().await;
    let mut owner = <sqlx::PgConnection as sqlx::Connection>::connect(&postgres.owner_url)
        .await
        .unwrap();
    migrations()
        .run_to(BEFORE_THE_ITEMS_WERE_KEYED, &mut owner)
        .await
        .unwrap();
    sqlx::raw_sql(ITEMS_OF_BEFORE)
        .execute(&mut owner)
        .await
        .unwrap();

    migrations().run(&mut owner).await.unwrap();

    let keyed: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cash_item WHERE pair_key IS NOT NULL")
            .fetch_one(&mut owner)
            .await
            .unwrap();
    assert_eq!(keyed, 0);
    let unproven: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_constraint WHERE NOT convalidated \
         AND conrelid IN ('cash_item'::regclass, 'cash_internal_pair'::regclass)",
    )
    .fetch_one(&mut owner)
    .await
    .unwrap();
    assert_eq!(unproven, 0);
}

const BEFORE_THE_LIST_OF_INPUTS: i64 = 111;
const PAYOUTS_OF_BEFORE_THE_LIST: &str = "INSERT INTO ledger_entry (entry_key, recorded_at) \
       SELECT 'payout:' || n, now() FROM generate_series(1, 3) n; \
     INSERT INTO payout_obligation (payment_id, debit_request_id, entry_key, merchant_id, owed, \
       offset_kept, sent, provenance, for_batch, batch_order) \
     VALUES (1, 'debit-1', 'payout:1', 5, 100, 0, 100, 'VERIFIED_LEGACY', true, 41), \
            (2, 'debit-2', 'payout:2', 5, 100, 100, 0, 'VERIFIED_LEGACY', true, 42), \
            (3, 'debit-3', 'payout:3', 5, 100, 0, 100, 'VERIFIED_LEGACY', false, NULL)";

#[tokio::test]
async fn the_payouts_marked_for_a_batch_before_the_list_are_listed_with_their_place_in_the_order() {
    let postgres = Postgres::start_unmigrated().await;
    let mut owner = <sqlx::PgConnection as sqlx::Connection>::connect(&postgres.owner_url)
        .await
        .unwrap();
    migrations()
        .run_to(BEFORE_THE_LIST_OF_INPUTS, &mut owner)
        .await
        .unwrap();
    sqlx::raw_sql(PAYOUTS_OF_BEFORE_THE_LIST)
        .execute(&mut owner)
        .await
        .unwrap();

    migrations().run(&mut owner).await.unwrap();

    let listed: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT payment_id, merchant_id, batch_order FROM payout_batch_input ORDER BY payment_id",
    )
    .fetch_all(&mut owner)
    .await
    .unwrap();
    assert_eq!(listed, [(1, 5, 41), (2, 5, 42)]);
}
