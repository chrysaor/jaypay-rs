mod support;

use sqlx::{Connection, PgConnection};
use support::Postgres;

const THE_RELEASE_BEFORE: i64 = 36;
const DROPPED: [&str; 4] = [
    "old_payout_sender_closure",
    "payout_cancellation_delivery",
    "payout_evidence_case",
    "payout_movement_delivery",
];
const TABLES: &str = "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' \
     AND tablename = ANY($1) ORDER BY tablename";
const NOT_TOLD: [&str; 6] = [
    "INSERT INTO payout_movement_delivery (attempt_key) VALUES ('settlement-7')",
    "INSERT INTO payout_movement_delivery (attempt_key, state, hold_queued_at) \
     VALUES ('settlement-7', 'HELD', now())",
    "INSERT INTO payout_movement_delivery \
         (attempt_key, transaction_number, state, acknowledged_at, return_number) \
     VALUES ('settlement-7', 71, 'ACKNOWLEDGED', now(), 72)",
    "INSERT INTO payout_cancellation_delivery \
         (attempt_key, payment_id, merchant_id, account_id, amount, currency, control_incarnation, \
          control_revision, obligation_revision, transaction_number, outcome) \
     VALUES ('settlement-7', 7, 1, 1, 5000, 'KRW', gen_random_uuid(), 4, 3, 71, 'CANCELLED')",
    "INSERT INTO payout_cancellation_delivery \
         (attempt_key, payment_id, merchant_id, account_id, amount, currency, control_incarnation, \
          control_revision, obligation_revision, transaction_number, outcome, state, hold_queued_at) \
     VALUES ('settlement-7', 7, 1, 1, 5000, 'KRW', gen_random_uuid(), 4, 3, 71, 'REFUSED', 'HELD', now())",
    "INSERT INTO payout_cancellation_delivery \
         (attempt_key, payment_id, merchant_id, account_id, amount, currency, control_incarnation, \
          control_revision, obligation_revision, transaction_number, outcome, state, acknowledged_at, \
          hold_queued_at) \
     VALUES ('settlement-7', 7, 1, 1, 5000, 'KRW', gen_random_uuid(), 4, 3, 71, 'CANCELLED', 'HELD', \
             now(), now())",
];
const TOLD: &str = "INSERT INTO payout_movement_delivery \
         (attempt_key, transaction_number, state, acknowledged_at, return_number, return_acknowledged_at) \
     VALUES ('settlement-7', 71, 'ACKNOWLEDGED', now(), 72, now()); \
     INSERT INTO payout_movement_delivery (attempt_key, state, hold_queued_at, hold_acknowledged_at) \
     VALUES ('settlement-8', 'HELD', now(), now())";

async fn of_the_release_before() -> (Postgres, PgConnection) {
    let postgres = Postgres::start().await;
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_RELEASE_BEFORE, &mut connection)
        .await
        .unwrap();
    sqlx::raw_sql("SET session_replication_role = replica")
        .execute(&mut connection)
        .await
        .unwrap();
    (postgres, connection)
}

async fn left(connection: &mut PgConnection) -> Vec<String> {
    sqlx::query_scalar(TABLES)
        .bind(&DROPPED[..])
        .fetch_all(connection)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_tables_of_the_old_sender_are_dropped_once_the_ledger_was_told_everything() {
    let (postgres, mut connection) = of_the_release_before().await;
    sqlx::raw_sql(TOLD).execute(&mut connection).await.unwrap();
    assert_eq!(left(&mut connection).await, DROPPED);

    postgres.migrations().run(&mut connection).await.unwrap();

    assert!(left(&mut connection).await.is_empty());
}

#[tokio::test]
async fn a_database_that_still_owes_the_ledger_an_answer_of_the_bank_is_refused_and_keeps_it() {
    let (postgres, mut connection) = of_the_release_before().await;

    for not_told in NOT_TOLD {
        sqlx::raw_sql(not_told)
            .execute(&mut connection)
            .await
            .unwrap();

        let refused = postgres
            .migrations()
            .run(&mut connection)
            .await
            .unwrap_err()
            .to_string();

        assert!(
            refused.contains("OLD_PAYOUT_EVIDENCE_NOT_TOLD"),
            "{not_told}: {refused}"
        );
        assert_eq!(left(&mut connection).await, DROPPED, "{not_told}");
        let removed = sqlx::raw_sql(
            "DELETE FROM payout_movement_delivery; DELETE FROM payout_cancellation_delivery",
        )
        .execute(&mut connection)
        .await
        .unwrap();
        assert_eq!(removed.rows_affected(), 1, "{not_told}");
    }

    postgres.migrations().run(&mut connection).await.unwrap();
    assert!(left(&mut connection).await.is_empty());
}
