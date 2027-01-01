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
