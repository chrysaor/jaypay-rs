use std::time::Duration;

use axum::Router;
use jaypay_common::{database::Database, metrics::Metrics};
use reqwest::StatusCode;
use serde_json::Value;
use sqlx::{Connection, PgConnection, Row};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::{net::TcpListener, time::sleep};

const POSTGRES: &str = "postgres";
const POSTGRES_TAG: &str =
    "18.7-alpine3.24@sha256:0115267ab5a509022df9319c77be365cef335adb71556c75f60f5360ee247e71";

struct Postgres {
    container: ContainerAsync<GenericImage>,
    port: u16,
}

impl Postgres {
    async fn start() -> Self {
        let container = GenericImage::new(POSTGRES, POSTGRES_TAG)
            .with_exposed_port(5432.tcp())
            .with_wait_for(WaitFor::message_on_stderr("listening on IPv4 address"))
            .with_env_var("POSTGRES_HOST_AUTH_METHOD", "trust")
            .with_env_var("POSTGRES_USER", "jaypay")
            .with_env_var("POSTGRES_DB", "wallet")
            .with_startup_timeout(Duration::from_secs(120))
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        let postgres = Self { container, port };
        for _ in 0..120 {
            if let Ok(connection) = PgConnection::connect(&postgres.url("wallet")).await {
                connection.close().await.unwrap();
                return postgres;
            }
            sleep(Duration::from_millis(250)).await;
        }
        panic!("PostgreSQL on port {} did not answer", postgres.port);
    }

    fn url(&self, database: &str) -> String {
        format!("postgres://jaypay@127.0.0.1:{}/{database}", self.port)
    }

    async fn database(&self, metrics: &Metrics) -> Database {
        Database::connect(&self.url("wallet"), None, metrics)
            .await
            .unwrap()
    }
}

async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{address}")
}

async fn get(url: String) -> (StatusCode, Value) {
    let response = reqwest::get(url).await.unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or_default())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_frame_reports_its_database_and_answers_no_route_yet() {
    let postgres = Postgres::start().await;
    let metrics = Metrics::default();
    let database = postgres.database(&metrics).await;
    database
        .migrate(wallet_service::migrations())
        .await
        .unwrap();
    let app = wallet_service::serving(metrics, database);
    let service = serve(app.service).await;
    let management = serve(app.management).await;

    for path in ["/health", "/health/live", "/health/ready"] {
        let (status, body) = get(format!("{management}{path}")).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }
    let (status, body) = get(format!("{service}/money/top-ups/1")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["path"], "/money/top-ups/1", "{body}");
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
        sqlx::raw_sql(migration)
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
