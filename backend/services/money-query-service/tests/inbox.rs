mod support;

#[test]
fn the_inbox_table_is_the_one_the_outlast_inbox_crate_creates() {
    assert_eq!(
        include_str!("../migrations/0002_durably_inbox.sql"),
        outlast::inbox::MIGRATIONS[0]
            .sql
            .replace("outlast", "durably")
    );
    assert_eq!(
        include_str!("../migrations/0004_durably_inbox_index.sql"),
        outlast::inbox::MIGRATIONS[1]
            .sql
            .replace("outlast", "durably")
    );
    assert_eq!(outlast::inbox::MIGRATIONS.len(), 2);
}

#[tokio::test]
async fn migrating_twice_leaves_only_the_outlast_inbox() {
    let postgres = support::Postgres::start().await;
    let database = postgres.database().await;
    database.migrate(postgres.migrations()).await.unwrap();
    database.migrate(postgres.migrations()).await.unwrap();

    let names: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables WHERE table_schema = 'public' \
         AND table_name IN ('durably_inbox', 'outlast_inbox') ORDER BY 1",
    )
    .fetch_all(database.pool())
    .await
    .unwrap();
    assert_eq!(names, ["outlast_inbox"]);
}
