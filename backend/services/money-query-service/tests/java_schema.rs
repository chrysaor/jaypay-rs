mod support;

use std::time::Duration;

use support::{MoneyQuery, Postgres, member, recharged};
use testcontainers::{GenericImage, ImageExt, core::WaitFor, runners::AsyncRunner};
use uuid::Uuid;

const JAVA: &str = "ghcr.io/chrysaor/jaypay-money-query-service";
const JAVA_0_9_0: &str =
    "v0.9.0@sha256:e763e4f44e515ad51177b01b685635b067ccd9c41a5986816ae19772cb612eae";
const NOWHERE: &str = "127.0.0.1:9";

async fn texts(query: &MoneyQuery, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql)
        .fetch_all(query.database.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_java_service_starts_on_a_database_rust_migrated_and_rust_starts_again_on_what_java_left()
 {
    let network = format!("money-query-{}", Uuid::new_v4());
    let postgres_name = format!("postgres-{}", Uuid::new_v4());
    let postgres = Postgres::start_in(Some((&network, &postgres_name))).await;
    let rust = MoneyQuery::start_on(postgres).await;
    let payer = member();
    rust.send(&recharged(&payer, 3000)).await;

    let java = GenericImage::new(JAVA, JAVA_0_9_0)
        .with_wait_for(WaitFor::message_on_stdout("Started MoneyQueryApplication"))
        .with_network(&network)
        .with_env_var(
            "SPRING_DATASOURCE_URL",
            format!("jdbc:postgresql://{postgres_name}:5432/money_query"),
        )
        .with_env_var("SPRING_DATASOURCE_PASSWORD", Uuid::new_v4().to_string())
        .with_env_var("KAFKA_BOOTSTRAP_SERVERS", NOWHERE)
        .with_env_var("AXON_AXONSERVER_ENABLED", "false")
        .with_env_var("DYNAMODB_TABLE_NAME", "MoneyIncreaseEventByRegion")
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .unwrap();
    java.stop().await.unwrap();

    assert_eq!(
        texts(
            &rust,
            "select version || ' ' || type from flyway_schema_history order by installed_rank"
        )
        .await,
        ["1 BASELINE"]
    );
    let again = MoneyQuery::start_on(rust.postgres).await;
    again.send(&recharged(&payer, 500)).await;
    assert_eq!(again.total_of(&payer).await, 3500);
}

#[tokio::test(flavor = "multi_thread")]
async fn migrates_the_schema_java_0_7_0_left_and_keeps_its_rows() {
    let postgres = Postgres::start().await;
    sqlx::raw_sql(include_str!("fixtures/schema-0.7.0.sql"))
        .execute(postgres.database().await.pool())
        .await
        .unwrap();

    let rust = MoneyQuery::start_on(postgres).await;
    let payer = member();
    rust.send(&recharged(&payer, 700)).await;

    assert_eq!(
        texts(&rust, "select processor_name from token_entry").await,
        ["upgrade-processor"]
    );
    assert_eq!(rust.total_of(&payer).await, 700);
}

#[test]
fn the_inbox_table_is_the_one_the_durably_inbox_crate_creates() {
    assert_eq!(
        include_str!("../migrations/0002_durably_inbox.sql"),
        durably_inbox::MIGRATIONS[0]
    );
    assert_eq!(
        include_str!("../migrations/0004_durably_inbox_index.sql"),
        durably_inbox::MIGRATIONS[1]
    );
    assert_eq!(durably_inbox::MIGRATIONS.len(), 2);
}
