mod support;

use sqlx::{AssertSqlSafe, Connection, PgConnection};
use support::Postgres;

const THE_RELEASE_BEFORE: i64 = 19;
const DROPPED: [&str; 2] = ["handover_comparison", "old_top_up_copy"];
const TABLES: &str = "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' \
     AND tablename = ANY($1) ORDER BY tablename";

async fn of_the_release_before(name: &str) -> (Postgres, PgConnection) {
    let postgres = Postgres::start().await;
    let mut maker = PgConnection::connect(&postgres.url("wallet"))
        .await
        .unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&mut maker)
        .await
        .unwrap();
    let mut connection = PgConnection::connect(&postgres.url(name)).await.unwrap();
    wallet_service::migrations()
        .run_to(THE_RELEASE_BEFORE, &mut connection)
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
async fn the_tables_of_the_handover_are_dropped_from_a_certified_database_and_a_copied_top_up_stays()
 {
    let (_postgres, mut connection) = of_the_release_before("certified").await;
    sqlx::raw_sql(
        "INSERT INTO top_up (request_id, membership_id, amount, copied_status) \
         VALUES ('old-1', '7', 1000, 'SUCCEEDED')",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    assert_eq!(left(&mut connection).await, DROPPED);

    wallet_service::migrations()
        .run(&mut connection)
        .await
        .unwrap();

    assert!(left(&mut connection).await.is_empty());
    let copied: Vec<String> = sqlx::query_scalar("SELECT request_id FROM top_up")
        .fetch_all(&mut connection)
        .await
        .unwrap();
    assert_eq!(copied, ["old-1"]);
}

#[tokio::test]
async fn a_database_whose_handover_was_not_certified_is_refused_and_keeps_both_tables() {
    let (_postgres, mut connection) = of_the_release_before("uncertified").await;
    sqlx::raw_sql(
        "UPDATE old_top_up_copy SET certified_at = NULL, retirement_id = NULL, final_comparison_id = NULL",
    )
    .execute(&mut connection)
    .await
    .unwrap();

    let refused = wallet_service::migrations()
        .run(&mut connection)
        .await
        .unwrap_err()
        .to_string();

    assert!(refused.contains("OLD_TOP_UPS_NOT_CERTIFIED"), "{refused}");
    assert_eq!(left(&mut connection).await, DROPPED);
}
