mod support;

use jaypay_common::{flow::FlowEvents, http_client::Url, metrics::Metrics};
use reqwest::StatusCode;
use serde_json::Value;
use sqlx::{Connection, PgConnection, Row};
use support::{Postgres, serve};

async fn get(url: String) -> (StatusCode, Value) {
    let response = reqwest::get(url).await.unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or_default())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_frame_reports_its_database_and_answers_only_its_routes() {
    let postgres = Postgres::start().await;
    let metrics = Metrics::default();
    let database = postgres.database(&metrics).await;
    database
        .migrate(wallet_service::migrations())
        .await
        .unwrap();
    let nowhere = Url::parse("http://127.0.0.1:9").unwrap();
    let settings = wallet_service::Settings {
        membership: nowhere.clone(),
        banking: nowhere.clone(),
        money: nowhere,
        request_timeout: jaypay_common::http_client::REQUEST_TIMEOUT,
        timing: Default::default(),
        deadline_attempts: wallet_service::DEADLINE_ATTEMPTS,
        top_ups_open: false,
        copy_old_top_ups_every: wallet_service::COPY_OLD_TOP_UPS_EVERY,
        approval: jaypay_common::approval::Tiers::new(100_000, 1_000_000, 1_000_000).unwrap(),
        approval_waits_at_most: std::time::Duration::from_secs(3600),
        compare_the_handover_every: std::time::Duration::from_secs(60 * 60),
        confirm_a_difference_after: std::time::Duration::ZERO,
        ledger_pass: wallet_service::adapter::ledger_pass::PassTiming::default(),
    };
    let app = wallet_service::serving(metrics, database, &settings, FlowEvents::waiting().0, None)
        .unwrap();
    let service = serve(app.service).await;
    let management = serve(app.management).await;

    for path in ["/health", "/health/live", "/health/ready"] {
        let (status, body) = get(format!("{management}{path}")).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }
    let (status, body) = get(format!("{service}/money/decrease-eda")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["path"], "/money/decrease-eda", "{body}");
    let metrics = reqwest::get(format!("{management}/metrics"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        metrics
            .lines()
            .any(|line| line.starts_with("db_pool_connections_max ")),
        "{metrics}"
    );

    postgres.container.stop().await.unwrap();

    let (status, body) = get(format!("{management}/health/ready")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["status"], "DOWN");
}

const SCHEMA: &str = "SELECT string_agg(line, E'\\n' ORDER BY line) FROM ( \
     SELECT format('%s.%s %s %s %s %s %s', table_name, column_name, data_type, is_nullable, coalesce(column_default, ''), is_identity, coalesce(identity_generation, '')) AS line \
     FROM information_schema.columns WHERE table_schema = 'public' AND table_name LIKE 'outlast\\_%' \
     UNION ALL \
     SELECT indexdef FROM pg_indexes WHERE schemaname = 'public' AND tablename LIKE 'outlast\\_%' \
     UNION ALL \
     SELECT format('%s %s %s', conrelid::regclass, conname, pg_get_constraintdef(oid)) FROM pg_constraint \
     WHERE connamespace = 'public'::regnamespace AND conrelid::regclass::text LIKE 'outlast\\_%' \
     UNION ALL \
     SELECT format('%s %s', tgrelid::regclass, pg_get_triggerdef(oid)) FROM pg_trigger \
     WHERE NOT tgisinternal AND tgrelid::regclass::text LIKE 'outlast\\_%' \
     ) AS schema";

async fn schema_of(url: &str) -> String {
    let mut connection = PgConnection::connect(url).await.unwrap();
    sqlx::query(SCHEMA)
        .fetch_one(&mut connection)
        .await
        .unwrap()
        .get::<Option<String>, _>(0)
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_migrations_create_the_outbox_inbox_deadline_and_saga_tables_as_the_outlast_release_defines_them()
 {
    let postgres = Postgres::start().await;
    let mut admin = PgConnection::connect(&postgres.url("wallet"))
        .await
        .unwrap();
    sqlx::raw_sql("CREATE DATABASE outlast_release")
        .execute(&mut admin)
        .await
        .unwrap();
    let mut release = PgConnection::connect(&postgres.url("outlast_release"))
        .await
        .unwrap();
    let modules = [
        outlast::outbox::MIGRATIONS,
        outlast::inbox::MIGRATIONS,
        outlast::deadline::MIGRATIONS,
        outlast::saga::MIGRATIONS,
    ];
    for migration in modules.concat() {
        sqlx::raw_sql(migration.sql)
            .execute(&mut release)
            .await
            .unwrap();
    }
    postgres
        .database(&Metrics::default())
        .await
        .migrate(wallet_service::migrations())
        .await
        .unwrap();

    let ours = schema_of(&postgres.url("wallet")).await;
    let theirs = schema_of(&postgres.url("outlast_release")).await;

    assert!(ours.contains("outlast_saga.state jsonb NO"), "{ours}");
    assert_eq!(ours, theirs);
}
