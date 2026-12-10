mod support;

use support::Postgres;

const OLD: [&str; 5] = [
    "durably_inbox",
    "durably_outbox",
    "durably_deadline",
    "durably_saga",
    "durably_event",
];
const COLUMNS_OF_THE_TABLES: i64 = 42;

const COLUMNS: &str = "SELECT count(*) FROM information_schema.columns old \
    JOIN information_schema.columns new \
      ON new.table_name = replace(old.table_name, 'durably_', 'outlast_') \
     AND new.column_name = old.column_name AND new.data_type = old.data_type \
    WHERE old.table_name = ANY($1)";
const WRITES: &str = "INSERT INTO durably_inbox (consumer, message_id) \
    VALUES ('reader', '5f0f3f2e-1d55-4f0a-9d0b-0a4e3c1f7b01') ON CONFLICT DO NOTHING";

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
    for _ in 0..2 {
        sqlx::query(WRITES).execute(database.pool()).await.unwrap();
    }
    let written: i64 =
        sqlx::query_scalar("SELECT count(*) FROM outlast_inbox WHERE consumer = 'reader'")
            .fetch_one(database.pool())
            .await
            .unwrap();

    assert_eq!(written, 1);
    assert_eq!(shared, COLUMNS_OF_THE_TABLES);
}
