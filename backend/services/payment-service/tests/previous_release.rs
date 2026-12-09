mod support;

use support::Postgres;

const OLD: [&str; 1] = ["durably_outbox"];
const COLUMNS_OF_THE_TABLES: i64 = 11;

const COLUMNS: &str = "SELECT count(*) FROM information_schema.columns old \
    JOIN information_schema.columns new \
      ON new.table_name = replace(old.table_name, 'durably_', 'outlast_') \
     AND new.column_name = old.column_name AND new.data_type = old.data_type \
    WHERE old.table_name = ANY($1)";

#[tokio::test(flavor = "multi_thread")]
async fn the_release_before_reads_and_writes_the_tables_of_the_crate_under_their_old_names() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    postgres.migrations().run(database.pool()).await.unwrap();
    let old: Vec<String> = OLD.iter().map(|name| (*name).to_owned()).collect();

    let shared: i64 = sqlx::query_scalar(COLUMNS)
        .bind(&old)
        .fetch_one(database.pool())
        .await
        .unwrap();
    let read: i64 = sqlx::query_scalar("SELECT count(*) FROM durably_outbox")
        .fetch_one(database.pool())
        .await
        .unwrap();

    assert_eq!(read, 0);
    assert_eq!(shared, COLUMNS_OF_THE_TABLES);
}
