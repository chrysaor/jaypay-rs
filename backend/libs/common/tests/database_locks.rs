mod support;

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use axum::{
    Router,
    extract::State,
    http::{StatusCode, Uri},
    response::Response,
    routing::post,
};
use jaypay_common::{
    database::{Database, Pool, START_WAIT},
    error::default_error,
    metrics::Metrics,
    server::App,
};
use serde_json::Value;
use sqlx::{Connection, PgConnection, migrate::Migrator};
use tokio::net::TcpListener;

const LOCK_WAIT: Duration = Duration::from_millis(300);
const ANSWERS_WITHIN: Duration = Duration::from_secs(2);

struct Service {
    _container: Box<dyn Send>,
    database: Database,
    url: String,
    metrics: Metrics,
}

async fn connected(pool: Pool) -> Service {
    let metrics = Metrics::default();
    let (container, _database) = support::postgres().await;
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    let url = format!("postgres://jaypay@127.0.0.1:{port}/consumer");
    let database = Database::connect_sized(&url, None, &metrics, START_WAIT, pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE record (id int PRIMARY KEY, changes int NOT NULL)")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("INSERT INTO record VALUES (1, 0), (2, 0)")
        .execute(database.pool())
        .await
        .unwrap();
    Service {
        _container: Box::new(container),
        database,
        url,
        metrics,
    }
}

async fn change(database: &Database, first: i32, second: Option<i32>) -> Result<(), sqlx::Error> {
    let mut transaction = database.begin().await?;
    sqlx::query("UPDATE record SET changes = changes + 1 WHERE id = $1")
        .bind(first)
        .execute(&mut *transaction)
        .await?;
    if let Some(second) = second {
        tokio::time::sleep(Duration::from_millis(200)).await;
        sqlx::query("UPDATE record SET changes = changes + 1 WHERE id = $1")
            .bind(second)
            .execute(&mut *transaction)
            .await?;
    }
    transaction.commit().await
}

async fn changes(State(database): State<Database>, uri: Uri) -> Response {
    match change(&database, 1, None).await {
        Ok(()) => default_error(StatusCode::NO_CONTENT, uri.path()),
        Err(failure) => {
            jaypay_common::database::noted(&failure);
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

async fn serve(service: &Service) -> String {
    let routes = Router::new()
        .route("/changes", post(changes))
        .with_state(service.database.clone());
    let app = App::with_database(routes, service.metrics.clone(), service.database.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app.service).await.unwrap() });
    format!("http://{address}")
}

async fn shown(database: &Database, setting: &str) -> String {
    sqlx::query_scalar("SELECT current_setting($1)")
        .bind(setting)
        .fetch_one(database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_connection_waits_a_second_for_a_lock_and_ten_idle_in_a_transaction_unless_set() {
    let service = connected(Pool::default()).await;

    assert_eq!(shown(&service.database, "lock_timeout").await, "1s");
    assert_eq!(
        shown(&service.database, "idle_in_transaction_session_timeout").await,
        "10s"
    );
}

#[tokio::test]
async fn a_request_that_waits_too_long_for_a_row_is_told_to_try_again() {
    let service = connected(Pool {
        lock_wait: LOCK_WAIT,
        ..Pool::default()
    })
    .await;
    let address = serve(&service).await;
    let mut holder = PgConnection::connect(&service.url).await.unwrap();
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT 1 FROM record WHERE id = 1 FOR UPDATE")
        .execute(&mut holder)
        .await
        .unwrap();
    let client = reqwest::Client::new();
    let started = Instant::now();

    let answer = client
        .post(format!("{address}/changes"))
        .send()
        .await
        .unwrap();
    let took = started.elapsed();
    let status = answer.status();
    let retry_after = answer
        .headers()
        .get("retry-after")
        .map(|value| value.to_str().unwrap().to_owned());
    let body: Value = answer.json().await.unwrap();
    sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    let later = client
        .post(format!("{address}/changes"))
        .send()
        .await
        .unwrap();

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "RECORD_BUSY");
    assert_eq!(retry_after.as_deref(), Some("1"));
    assert!(
        took >= LOCK_WAIT,
        "answered after {took:?}, before the wait"
    );
    assert!(took < ANSWERS_WITHIN, "answered after {took:?}");
    assert_eq!(later.status(), StatusCode::NO_CONTENT);
    let given_back = Instant::now();
    while service.database.usage().active > 0 && given_back.elapsed() < ANSWERS_WITHIN {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(service.database.usage().active, 0);
    let text = service.metrics.encode();
    assert!(!text.contains("db_lock_timeouts_total 0"), "{text}");
}

#[tokio::test]
async fn a_deadlock_is_counted_and_ends_one_of_the_two_transactions() {
    let service = connected(Pool {
        lock_wait: Duration::from_secs(5),
        ..Pool::default()
    })
    .await;

    let (one, other) = tokio::join!(
        change(&service.database, 1, Some(2)),
        change(&service.database, 2, Some(1))
    );

    let failed: Vec<sqlx::Error> = [one, other].into_iter().filter_map(Result::err).collect();
    assert_eq!(failed.len(), 1, "{failed:?}");
    jaypay_common::database::noted(&failed[0]);
    let text = service.metrics.encode();
    assert!(!text.contains("db_deadlocks_total 0"), "{text}");
}

#[tokio::test]
async fn a_transaction_left_idle_is_ended_and_gives_its_row_back() {
    let service = connected(Pool {
        idle_transaction: LOCK_WAIT,
        ..Pool::default()
    })
    .await;
    let mut left = service.database.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM record WHERE id = 1 FOR UPDATE")
        .execute(&mut *left)
        .await
        .unwrap();

    tokio::time::sleep(LOCK_WAIT * 3).await;

    assert!(change(&service.database, 1, None).await.is_ok());
    assert!(sqlx::query("SELECT 1").execute(&mut *left).await.is_err());
}

#[tokio::test]
async fn a_migration_waits_for_a_lock_longer_than_a_request_does() {
    let service = connected(Pool {
        lock_wait: LOCK_WAIT,
        ..Pool::default()
    })
    .await;
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("a_migration_waits_for_a_lock");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("0001_add_a_column.sql"),
        "ALTER TABLE record ADD COLUMN noted_at timestamptz;",
    )
    .unwrap();
    let migrator = Migrator::new(folder.as_path()).await.unwrap();
    let mut holder = PgConnection::connect(&service.url).await.unwrap();
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("LOCK TABLE record IN ACCESS SHARE MODE")
        .execute(&mut holder)
        .await
        .unwrap();
    let releases = tokio::spawn(async move {
        tokio::time::sleep(LOCK_WAIT * 3).await;
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    });

    let migrated = service.database.migrate(migrator).await;

    releases.await.unwrap();
    assert!(migrated.is_ok(), "{migrated:?}");
    assert_eq!(
        shown(&service.database, "lock_timeout").await,
        format!("{}ms", LOCK_WAIT.as_millis())
    );
}
