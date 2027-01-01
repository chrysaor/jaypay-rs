mod support;

use std::{cell::Cell, time::Duration};

use sqlx::{AssertSqlSafe, Connection, PgConnection};
use support::{Postgres, old_top_ups::never_retired_in};

const THE_RELEASE_BEFORE: i64 = 114;
const DROPPED: [&str; 7] = [
    "payout_handover",
    "payout_limit_receipt",
    "payout_limit_request",
    "refund_line_authority",
    "single_payout_grant_closure",
    "top_up_admission",
    "wallet_recharged_set_aside",
];
const DROPPED_FUNCTIONS: [&str; 4] = [
    "approve_payout_limit",
    "change_payout_limit",
    "keep_payout_limit_history",
    "request_payout_limit",
];
const READ_BY_0_23_0: [&str; 7] = [
    "payout_budget_limit",
    "payout_cancellation",
    "payout_evidence_hold",
    "payout_movement",
    "payout_reservation",
    "payout_return",
    "top_up_retirement",
];
const TABLES: &str = "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' \
     AND tablename = ANY($1) ORDER BY tablename";
const FUNCTIONS: &str = "SELECT proname::text FROM pg_proc \
     WHERE pronamespace = 'public'::regnamespace AND proname = ANY($1) ORDER BY proname";
const APPLIED: &str = "SELECT max(version) FROM _sqlx_migrations WHERE success";

async fn of_the_release_before() -> (Postgres, PgConnection) {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_RELEASE_BEFORE, &mut connection)
        .await
        .unwrap();
    (postgres, connection)
}

async fn named(connection: &mut PgConnection, query: &'static str, names: &[&str]) -> Vec<String> {
    sqlx::query_scalar(query)
        .bind(names)
        .fetch_all(connection)
        .await
        .unwrap()
}

async fn rows(connection: &mut PgConnection) -> Vec<String> {
    let mut rows = Vec::new();
    for table in DROPPED.iter().chain(&READ_BY_0_23_0) {
        rows.push(
            sqlx::query_scalar(AssertSqlSafe(format!(
                "SELECT '{table}' || coalesce(jsonb_agg(to_jsonb(kept)), '[]')::text FROM {table} kept"
            )))
            .fetch_one(&mut *connection)
            .await
            .unwrap(),
        );
    }
    rows
}

async fn refused_and_left_as_it_is(
    postgres: &Postgres,
    connection: &mut PgConnection,
    because: &str,
) {
    let before = rows(connection).await;

    let refused = postgres
        .migrations()
        .run(&mut *connection)
        .await
        .unwrap_err()
        .to_string();

    assert!(refused.contains(because), "{refused}");
    assert_eq!(rows(connection).await, before);
    assert_eq!(
        named(connection, FUNCTIONS, &DROPPED_FUNCTIONS).await,
        DROPPED_FUNCTIONS
    );
    let applied: i64 = sqlx::query_scalar(APPLIED)
        .fetch_one(&mut *connection)
        .await
        .unwrap();
    assert_eq!(applied, THE_RELEASE_BEFORE);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_no_release_reads_is_dropped_and_what_0_23_0_reads_stays() {
    let (postgres, mut connection) = of_the_release_before().await;
    assert_eq!(named(&mut connection, TABLES, &DROPPED).await, DROPPED);

    postgres.migrations().run(&mut connection).await.unwrap();

    assert!(named(&mut connection, TABLES, &DROPPED).await.is_empty());
    assert!(
        named(&mut connection, FUNCTIONS, &DROPPED_FUNCTIONS)
            .await
            .is_empty()
    );
    assert_eq!(
        named(&mut connection, TABLES, &READ_BY_0_23_0).await,
        READ_BY_0_23_0
    );
    let starts_on_0_23_0: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM top_up_retirement)")
            .fetch_one(&mut connection)
            .await
            .unwrap();
    assert!(starts_on_0_23_0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_whose_old_top_ups_were_not_retired_is_refused_and_keeps_every_row() {
    let (postgres, mut connection) = of_the_release_before().await;
    never_retired_in(&postgres).await;

    refused_and_left_as_it_is(&postgres, &mut connection, "OLD_TOP_UPS_NOT_RETIRED").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_of_the_payouts_sent_one_by_one_above_zero_is_refused_until_it_is_lowered() {
    let (postgres, mut connection) = of_the_release_before().await;
    sqlx::raw_sql(
        "INSERT INTO payout_budget_limit (incarnation, round_id, currency, merchant_id, \
         round_count, round_amount, unresolved_count, unresolved_amount) \
         SELECT incarnation, 1, 'KRW', NULL, 0, 0, 0, 1 FROM payout_control",
    )
    .execute(&mut connection)
    .await
    .unwrap();

    refused_and_left_as_it_is(&postgres, &mut connection, "OLD_PAYOUT_LIMITS_ABOVE_ZERO").await;

    sqlx::raw_sql("UPDATE payout_budget_limit SET unresolved_amount = 0")
        .execute(&mut connection)
        .await
        .unwrap();
    postgres.migrations().run(&mut connection).await.unwrap();
    assert!(named(&mut connection, TABLES, &DROPPED).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_approved_while_the_tables_are_dropped_is_seen_and_refused() {
    let (postgres, mut connection) = of_the_release_before().await;
    let mut approver = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let mut approval = approver.begin().await.unwrap();
    sqlx::raw_sql(
        "SELECT pg_advisory_xact_lock(hashtext('payout-budget'), hashtext('KRW')); \
         INSERT INTO payout_budget_limit (incarnation, round_id, currency, merchant_id, \
         round_count, round_amount, unresolved_count, unresolved_amount) \
         SELECT incarnation, 1, 'KRW', NULL, 0, 0, 0, 1 FROM payout_control",
    )
    .execute(&mut *approval)
    .await
    .unwrap();
    let mut onlooker = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let migrator = postgres.migrations();
    let dropped = Cell::new(false);
    let dropping = async {
        let outcome = migrator.run(&mut connection).await;
        dropped.set(true);
        outcome
    };
    let approving = async {
        while !dropped.get()
            && !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND NOT granted)",
            )
            .fetch_one(&mut onlooker)
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        approval.commit().await.unwrap();
    };

    let (outcome, ()) = tokio::join!(dropping, approving);

    let refused = outcome.unwrap_err().to_string();
    assert!(
        refused.contains("OLD_PAYOUT_LIMITS_ABOVE_ZERO"),
        "{refused}"
    );
    assert_eq!(named(&mut connection, TABLES, &DROPPED).await, DROPPED);
    assert_eq!(
        named(&mut connection, FUNCTIONS, &DROPPED_FUNCTIONS).await,
        DROPPED_FUNCTIONS
    );
}

const THE_TABLES_ARE_DROPPED: i64 = 115;
const NOT_RESOLVED: &str = "OLD_PAYOUT_NOT_RESOLVED";
const NOT_COMPARED: &str = "OLD_PAYOUT_NOT_COMPARED_WITH_THE_BANK";
const RUNBOOK: &str = "see docs/runbooks/old-payouts-before-0-23-0.md";
const RESERVED: &str = "\
    INSERT INTO ledger_entry (entry_key, recorded_at) VALUES \
      ('payout:71', '2026-01-11T03:00:00Z'), ('confirmed:payout:71', '2026-01-11T03:00:00Z'), \
      ('top-up-a', '2026-01-11T03:00:00Z'); \
    INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
      ('payout:71', 'MERCHANT_PAYABLES', '5', 3000, 'KRW'), \
      ('payout:71', 'BANK_TRANSFER_CLEARING', 'payout:71', -3000, 'KRW'), \
      ('confirmed:payout:71', 'BANK_TRANSFER_CLEARING', 'payout:71', 3000, 'KRW'), \
      ('confirmed:payout:71', 'BANK', '', -3000, 'KRW'), \
      ('top-up-a', 'BANK', '', 300, 'KRW'), ('top-up-a', 'WALLET', '7', -300, 'KRW'); \
    INSERT INTO payout_obligation (payment_id, debit_request_id, entry_key, merchant_id, owed, \
      offset_kept, sent, provenance, control_incarnation, control_revision) \
      SELECT 71, 'payment-71-decrease', 'payout:71', 5, 3000, 0, 3000, 'LIVE', incarnation, 1 \
      FROM payout_control; \
    INSERT INTO payout_reservation (payment_id, attempt_key, sent, currency, merchant_id, \
      incarnation, control_revision, round_id, account_id) \
      SELECT 71, 'settlement-71-2', 3000, 'KRW', 5, incarnation, 1, 1, 9 FROM payout_control";
const MOVED: &str = "INSERT INTO payout_movement (payment_id, transaction_number) VALUES (71, 100)";
const RETURNED: &str = "INSERT INTO payout_return (payment_id, return_number) VALUES (71, 201)";
const HELD: &str = "INSERT INTO payout_evidence_hold (payment_id, attempt_key, account_id, prior_grant) \
     VALUES (71, 'settlement-71-2', 9, true)";
const WALKED: &str = "\
    INSERT INTO cash_item (account, currency, side, line_id, entry_key, request_id, amount, occurred_at, \
      first_day, state, ledger_xid) \
    SELECT 'settlement', line.currency, 'LEDGER', line.line_id, line.entry_key, 'settlement-71-2', \
      line.amount, entry.recorded_at, '2026-01-11', 'UNMATCHED', entry.posting_xid \
    FROM ledger_line line JOIN ledger_entry entry USING (entry_key) \
    WHERE line.entry_key = 'confirmed:payout:71' AND line.account_type = 'BANK'";
const MATCHED: &str = "UPDATE cash_item SET judged_at = now(), closed_at = now() \
     WHERE entry_key = 'confirmed:payout:71'";
const ANOTHER_ENTRY_UNDER_ITS_REQUEST: &str = "\
    INSERT INTO cash_item (account, currency, side, line_id, entry_key, request_id, amount, occurred_at, \
      first_day, state, ledger_xid) \
    SELECT 'settlement', line.currency, 'LEDGER', line.line_id, line.entry_key, 'settlement-71-2', \
      line.amount, entry.recorded_at, '2026-01-11', 'UNMATCHED', entry.posting_xid \
    FROM ledger_line line JOIN ledger_entry entry USING (entry_key) \
    WHERE line.entry_key = 'top-up-a' AND line.account_type = 'BANK'";
const THE_COMPARISON_BEGAN_AFTER_IT: &str = "\
    SET session_replication_role = replica; \
    INSERT INTO cash_genesis (account, currency, source, statement_day, revision, document, digest, \
      bank_close, listed_at, basis_id, ledger_cut_off, ledger_watermark, ledger_balance, walk_from) \
    SELECT 'settlement', 'KRW', 'bank', '2026-01-12', 1, 'of-the-test', sha256('of-the-test'), 0, now(), \
      1, now(), pg_current_xact_id(), 0, pg_current_xact_id(); \
    SET session_replication_role = origin";
const THE_LIMITS_OF_THE_BATCHES: &str = "SELECT jsonb_agg(jsonb_build_array( \
       proname, proacl::text, proconfig, prosecdef, proowner::regrole::text, provolatile, \
       pg_get_function_identity_arguments(oid)) ORDER BY proname)::text \
     FROM pg_proc WHERE pronamespace = 'public'::regnamespace AND proname = ANY(ARRAY[ \
       'change_payout_batch_limit', 'request_payout_batch_limit', 'approve_payout_batch_limit'])";
const THE_LIMITS_READ_AN_OLD_TABLE: &str = "SELECT prosrc ~ 'payout_(budget_limit|reservation|movement|\
     cancellation|evidence_hold)' FROM pg_proc WHERE proname = 'change_payout_batch_limit'";

async fn with_an_old_payout(left_as: &[&'static str]) -> (Postgres, PgConnection) {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_TABLES_ARE_DROPPED, &mut connection)
        .await
        .unwrap();
    for statement in [RESERVED].iter().chain(left_as) {
        sqlx::raw_sql(*statement)
            .execute(&mut connection)
            .await
            .unwrap();
    }
    (postgres, connection)
}

async fn applied(connection: &mut PgConnection) -> i64 {
    sqlx::query_scalar(APPLIED)
        .fetch_one(connection)
        .await
        .unwrap()
}

async fn refused_with(postgres: &Postgres, connection: &mut PgConnection, code: &str) {
    let refused = postgres
        .migrations()
        .run(&mut *connection)
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains(code), "{refused}");
    assert!(refused.contains(RUNBOOK), "{refused}");
    assert_eq!(applied(connection).await, THE_TABLES_ARE_DROPPED);
    let reads: bool = sqlx::query_scalar(THE_LIMITS_READ_AN_OLD_TABLE)
        .fetch_one(connection)
        .await
        .unwrap();
    assert!(reads);
}

async fn taken(postgres: &Postgres, connection: &mut PgConnection) {
    postgres.migrations().run(&mut *connection).await.unwrap();
    assert!(applied(connection).await > THE_TABLES_ARE_DROPPED);
    let reads: bool = sqlx::query_scalar(THE_LIMITS_READ_AN_OLD_TABLE)
        .fetch_one(connection)
        .await
        .unwrap();
    assert!(!reads);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_payout_the_bank_has_not_answered_or_that_is_held_is_refused() {
    for left_as in [&[][..], &[MOVED, WALKED, MATCHED, HELD]] {
        let (postgres, mut connection) = with_an_old_payout(left_as).await;

        refused_with(&postgres, &mut connection, NOT_RESOLVED).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_payout_is_refused_until_the_comparison_of_0_23_0_walked_and_matched_its_entry() {
    let (postgres, mut connection) = with_an_old_payout(&[MOVED]).await;
    refused_with(&postgres, &mut connection, NOT_COMPARED).await;

    sqlx::raw_sql(WALKED)
        .execute(&mut connection)
        .await
        .unwrap();
    refused_with(&postgres, &mut connection, NOT_COMPARED).await;

    sqlx::raw_sql(MATCHED)
        .execute(&mut connection)
        .await
        .unwrap();
    taken(&postgres, &mut connection).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_payout_that_came_back_is_refused_until_its_entry_was_walked_and_may_stay_open() {
    let (postgres, mut connection) = with_an_old_payout(&[MOVED, RETURNED]).await;
    refused_with(&postgres, &mut connection, NOT_COMPARED).await;

    sqlx::raw_sql(WALKED)
        .execute(&mut connection)
        .await
        .unwrap();
    taken(&postgres, &mut connection).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn another_entry_that_waits_under_the_request_of_an_old_payout_is_refused() {
    let (postgres, mut connection) =
        with_an_old_payout(&[MOVED, WALKED, MATCHED, ANOTHER_ENTRY_UNDER_ITS_REQUEST]).await;

    refused_with(&postgres, &mut connection, NOT_COMPARED).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_payout_of_before_the_start_of_the_comparison_is_not_asked_for_an_item() {
    let (postgres, mut connection) =
        with_an_old_payout(&[MOVED, THE_COMPARISON_BEGAN_AFTER_IT]).await;

    taken(&postgres, &mut connection).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_limits_of_the_batches_keep_their_grants_and_settings_without_the_old_tables() {
    let (postgres, mut connection) = with_an_old_payout(&[MOVED, WALKED, MATCHED]).await;
    let before: String = sqlx::query_scalar(THE_LIMITS_OF_THE_BATCHES)
        .fetch_one(&mut connection)
        .await
        .unwrap();

    taken(&postgres, &mut connection).await;

    let after: String = sqlx::query_scalar(THE_LIMITS_OF_THE_BATCHES)
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(after, before);
    assert!(after.contains("change_payout_batch_limit"), "{after}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_written_while_the_old_payouts_are_checked_is_seen_and_refused() {
    let (postgres, mut connection) = with_an_old_payout(&[MOVED, WALKED, MATCHED]).await;
    let mut writer = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let mut writing = writer.begin().await.unwrap();
    sqlx::raw_sql(HELD).execute(&mut *writing).await.unwrap();
    let mut onlooker = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let migrator = postgres.migrations();
    let checked = Cell::new(false);
    let checking = async {
        let outcome = migrator.run(&mut connection).await;
        checked.set(true);
        outcome
    };
    let holding = async {
        while !checked.get()
            && !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'relation' AND NOT granted)",
            )
            .fetch_one(&mut onlooker)
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        writing.commit().await.unwrap();
    };

    let (outcome, ()) = tokio::join!(checking, holding);

    let refused = outcome.unwrap_err().to_string();
    assert!(refused.contains(NOT_RESOLVED), "{refused}");
    assert_eq!(applied(&mut connection).await, THE_TABLES_ARE_DROPPED);
}
