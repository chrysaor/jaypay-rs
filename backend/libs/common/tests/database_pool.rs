mod support;

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use axum::{
    Router,
    extract::State,
    http::{StatusCode, Uri},
    response::Response,
    routing::get,
};
use jaypay_common::{
    database::{Database, HibernateIds, Pool, START_WAIT},
    error::default_error,
    metrics::Metrics,
    server::App,
};
use serde_json::Value;
use tokio::net::TcpListener;

const WAIT: Duration = Duration::from_millis(300);
const ANSWERS_WITHIN: Duration = Duration::from_secs(2);

async fn connected(metrics: &Metrics, pool: Pool) -> (impl Sized, Database) {
    let (container, _database) = support::postgres().await;
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    let database = Database::connect_sized(
        &format!("postgres://jaypay@127.0.0.1:{port}/consumer"),
        None,
        metrics,
        START_WAIT,
        pool,
    )
    .await
    .unwrap();
    (container, database)
}

async fn reads(State(database): State<Database>, uri: Uri) -> Response {
    match database.acquire().await {
        Ok(_) => default_error(StatusCode::NO_CONTENT, uri.path()),
        Err(failure) => {
            jaypay_common::database::noted(&failure);
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

async fn fails(uri: Uri) -> Response {
    default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
}

async fn serve(database: Database, metrics: Metrics) -> String {
    let routes = Router::new()
        .route("/reads", get(reads))
        .route("/fails", get(fails))
        .with_state(database.clone());
    let app = App::with_database(routes, metrics, database);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app.service).await.unwrap() });
    format!("http://{address}")
}

#[tokio::test]
async fn a_pool_opens_ten_connections_unless_the_settings_say_otherwise() {
    let metrics = Metrics::default();
    let (_container, database) = connected(&metrics, Pool::default()).await;

    assert_eq!(database.usage().max, 10);
    assert!(metrics.encode().contains("db_pool_connections_max 10"));
}

#[tokio::test]
async fn a_request_that_gets_no_connection_in_time_is_told_to_try_again() {
    let metrics = Metrics::default();
    let pool = Pool {
        size: 2,
        wait: WAIT,
        ..Pool::default()
    };
    let (_container, database) = connected(&metrics, pool).await;
    let service = serve(database.clone(), metrics.clone()).await;
    let _first = database.acquire().await.unwrap();
    let _second = database.acquire().await.unwrap();
    let started = Instant::now();

    let answer = reqwest::get(format!("{service}/reads")).await.unwrap();
    let took = started.elapsed();
    let status = answer.status();
    let retry_after = answer
        .headers()
        .get("retry-after")
        .map(|value| value.to_str().unwrap().to_owned());
    let body: Value = answer.json().await.unwrap();

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "DATABASE_BUSY");
    assert_eq!(retry_after.as_deref(), Some("1"));
    assert!(took >= WAIT, "answered after {took:?}, before the wait");
    assert!(took < ANSWERS_WITHIN, "answered after {took:?}");
    let text = metrics.encode();
    assert!(!text.contains("db_pool_timeouts_total 0"), "{text}");
    assert!(text.contains("db_pool_wait_seconds_count 3"), "{text}");
}

#[tokio::test]
async fn a_failure_that_is_not_a_full_pool_stays_a_server_error() {
    let metrics = Metrics::default();
    let (_container, database) = connected(&metrics, Pool::default()).await;
    let service = serve(database, metrics.clone()).await;

    let answer = reqwest::get(format!("{service}/fails")).await.unwrap();

    assert_eq!(answer.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn a_request_that_got_no_connection_from_a_database_that_does_not_answer_is_told_to_come_again()
 {
    let metrics = Metrics::default();
    let pool = Pool {
        size: 2,
        wait: WAIT,
        ..Pool::default()
    };
    let (container, database) = connected(&metrics, pool).await;
    let service = serve(database, metrics.clone()).await;
    drop(container);

    let answer = reqwest::get(format!("{service}/reads")).await.unwrap();
    let status = answer.status();
    let retry_after = answer
        .headers()
        .get("retry-after")
        .map(|value| value.to_str().unwrap().to_owned());
    let body: Value = answer.json().await.unwrap();

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "DATABASE_UNAVAILABLE");
    assert_eq!(retry_after.as_deref(), Some("1"));
}

#[tokio::test]
async fn a_transaction_waits_for_a_connection_no_longer_than_any_other_caller() {
    let metrics = Metrics::default();
    let pool = Pool {
        size: 1,
        wait: WAIT,
        ..Pool::default()
    };
    let (_container, database) = connected(&metrics, pool).await;
    let _held = database.begin().await.unwrap();
    let started = Instant::now();

    let refused = database.begin().await;

    assert!(matches!(refused, Err(sqlx::Error::PoolTimedOut)));
    assert!(started.elapsed() >= WAIT);
    assert!(started.elapsed() < ANSWERS_WITHIN);
}

#[tokio::test]
async fn an_id_taken_from_the_sequence_while_the_first_block_is_read_is_given_to_nobody_else() {
    let metrics = Metrics::default();
    let pool = Pool {
        size: 1,
        ..Pool::default()
    };
    let (_container, database) = connected(&metrics, pool).await;
    sqlx::query("CREATE SEQUENCE shared_seq START WITH 1 INCREMENT BY 50")
        .execute(database.pool())
        .await
        .unwrap();
    let ids = HibernateIds::of("shared_seq");
    let taken = || async {
        let mut connection = database.acquire().await.unwrap();
        sqlx::query_scalar::<_, i64>("SELECT nextval('shared_seq')")
            .fetch_one(&mut *connection)
            .await
            .unwrap()
    };
    let only_connection = database.acquire().await.unwrap();

    let (first, beside, ()) = tokio::join!(ids.next(&database), taken(), async {
        drop(only_connection)
    });

    let mut given = vec![first.unwrap(), beside];
    for _ in 0..120 {
        given.push(ids.next(&database).await.unwrap());
    }
    let different: std::collections::BTreeSet<_> = given.iter().collect();
    assert_eq!(different.len(), given.len(), "{given:?}");
    assert_eq!(given[..2], [1, 51]);
}

fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn every_service_tells_the_pool_when_its_store_fails() {
    const MAPPER: &str = "fn failed(failure: sqlx::Error) -> StoreFailed {\n";
    const NOTED: &str = "    jaypay_common::database::noted(&failure);\n";
    let services = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../services");
    let mut files = Vec::new();
    for service in fs::read_dir(services).unwrap() {
        let source = service.unwrap().path().join("src");
        if source.is_dir() {
            sources(&source, &mut files);
        }
    }
    let mut mappers = 0;
    let mut silent = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        for (at, _) in text.match_indices(MAPPER) {
            mappers += 1;
            if !text[at + MAPPER.len()..].starts_with(NOTED) {
                silent.push(file.display().to_string());
            }
        }
        let erased = text.matches("Err(_) => default_error(").count();
        let raw = text.matches("sqlx::Error>").count();
        if erased > 0 && raw > 0 && !text.contains("database::noted(") {
            silent.push(format!(
                "{} answers a sqlx error it does not note",
                file.display()
            ));
        }
    }

    assert!(mappers >= 9, "found {mappers} mappers of a store failure");
    assert_eq!(silent, Vec::<String>::new());
}
