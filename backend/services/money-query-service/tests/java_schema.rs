mod support;

use support::{MoneyQuery, Postgres, member, recharged};

const LEFT_OF_JAVA: &str = "select relname::text from pg_class where relname in \
    ('association_value_entry', 'dead_letter_entry', 'domain_event_entry', 'saga_entry', \
     'snapshot_event_entry', 'token_entry', 'flyway_schema_history', \
     'association_value_entry_seq', 'domain_event_entry_seq')";

async fn texts(query: &MoneyQuery, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql)
        .fetch_all(query.database.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn migrates_the_schema_java_0_7_0_left_and_drops_what_only_java_read() {
    let postgres = Postgres::start().await;
    sqlx::raw_sql(include_str!("fixtures/schema-0.7.0.sql"))
        .execute(postgres.database().await.pool())
        .await
        .unwrap();

    let rust = MoneyQuery::start_on(postgres).await;
    let payer = member();
    rust.send(&recharged(&payer, 700)).await;

    assert_eq!(texts(&rust, LEFT_OF_JAVA).await, Vec::<String>::new());
    assert_eq!(rust.total_of(&payer).await, 700);
}

#[test]
fn the_inbox_table_is_the_one_the_outlast_inbox_crate_creates() {
    assert_eq!(
        include_str!("../migrations/0002_durably_inbox.sql"),
        outlast::inbox::MIGRATIONS[0].replace("outlast", "durably")
    );
    assert_eq!(
        include_str!("../migrations/0004_durably_inbox_index.sql"),
        outlast::inbox::MIGRATIONS[1].replace("outlast", "durably")
    );
    assert_eq!(outlast::inbox::MIGRATIONS.len(), 2);
}
