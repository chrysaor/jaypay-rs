use crate::support::Postgres;
use sqlx::{Connection, PgConnection};

const THE_MIGRATION: &str = include_str!("../../migrations/0087_payout_cancellation_outcome.sql");
const THE_MIGRATION_BEFORE: i64 = 86;
const A_CANCELLATION_OF_BEFORE: &str = "\
SET session_replication_role = replica; \
INSERT INTO payout_cancellation (payment_id, transaction_number, verified_control_revision) \
VALUES (7, 71, 3)";

#[tokio::test]
async fn the_migration_names_every_closing_of_before_a_cancellation_and_takes_no_closing_without_a_name()
 {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_MIGRATION_BEFORE, &mut connection)
        .await
        .unwrap();
    sqlx::raw_sql(A_CANCELLATION_OF_BEFORE)
        .execute(&mut connection)
        .await
        .unwrap();

    let mut work = connection.begin().await.unwrap();
    sqlx::raw_sql(THE_MIGRATION)
        .execute(&mut *work)
        .await
        .unwrap();
    work.commit().await.unwrap();

    let named: Vec<String> = sqlx::query_scalar("SELECT outcome FROM payout_cancellation")
        .fetch_all(&mut connection)
        .await
        .unwrap();
    assert_eq!(named, ["CANCELLED"]);
    for (unnamed, constraint) in [
        ("(8, 72)", "outcome"),
        ("(8, 72, 'LANDED')", "payout_cancellation_outcome_check"),
    ] {
        let columns = if unnamed.contains('\'') {
            "(payment_id, transaction_number, outcome)"
        } else {
            "(payment_id, transaction_number)"
        };
        let refused = sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO payout_cancellation {columns} VALUES {unnamed}"
        )))
        .execute(&mut connection)
        .await
        .unwrap_err()
        .to_string();
        assert!(refused.contains(constraint), "{refused}");
    }
}
