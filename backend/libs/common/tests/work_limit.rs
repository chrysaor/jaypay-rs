mod support;

use std::{
    sync::Arc,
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
    database::{self, Database, Pool, START_WAIT},
    error::default_error,
    metrics::Metrics,
    server::{self, App},
};
use serde_json::Value;
use tokio::{net::TcpListener, sync::Notify, task::JoinSet, time::sleep};

const LIMIT: u32 = 4;
const REQUESTS: usize = 40;
const REFUSED_WITHIN: Duration = Duration::from_millis(500);
const POOL_WAIT: Duration = Duration::from_secs(2);
const HELD: Duration = Duration::from_millis(20);
const WORKER_WAITS_AT_MOST: Duration = Duration::from_secs(1);

#[derive(Clone)]
struct Service {
    database: Database,
    released: Arc<Notify>,
}

async fn connected(metrics: &Metrics, size: u32) -> (impl Sized, Database) {
    let (container, _database) = support::postgres().await;
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    let database = Database::connect_sized(
        &format!("postgres://jaypay@127.0.0.1:{port}/consumer"),
        None,
        metrics,
        START_WAIT,
        Pool {
            size,
            wait: POOL_WAIT,
            ..Pool::default()
        },
    )
    .await
    .unwrap();
    (container, database)
}

async fn reads(State(service): State<Service>, uri: Uri) -> Response {
    match service.database.acquire().await {
        Ok(_connection) => {
            sleep(HELD).await;
            default_error(StatusCode::NO_CONTENT, uri.path())
        }
        Err(failure) => {
            database::noted(&failure);
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

async fn outlives(State(service): State<Service>, uri: Uri) -> Response {
    let released = service.released.clone();
    let _ = database::on_a_task_of_its_own(async move { released.notified().await }).await;
    default_error(StatusCode::NO_CONTENT, uri.path())
}

async fn serve(database: Database, metrics: Metrics, limit: u32) -> (String, String, Arc<Notify>) {
    let released = Arc::new(Notify::new());
    let routes = Router::new()
        .route("/reads", get(reads))
        .route("/outlives", get(outlives))
        .with_state(Service {
            database: database.clone(),
            released: released.clone(),
        });
    let app = App::with_database(routes, metrics.clone(), database);
    let service = server::at_most(app.service, limit, &metrics);
    let requests = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let management = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = requests.local_addr().unwrap();
    let managed = management.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(requests, service).await.unwrap() });
    tokio::spawn(async move { axum::serve(management, app.management).await.unwrap() });
    (
        format!("http://{address}"),
        format!("http://{managed}"),
        released,
    )
}

async fn asked(url: String) -> (StatusCode, Option<String>, Value, Duration) {
    let started = Instant::now();
    let answer = reqwest::get(url).await.unwrap();
    let status = answer.status();
    let retry_after = answer
        .headers()
        .get("retry-after")
        .map(|value| value.to_str().unwrap().to_owned());
    let body = answer.json().await.unwrap_or(Value::Null);
    (status, retry_after, body, started.elapsed())
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(5), "{what}");
        sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn work_over_the_limit_is_refused_at_once_while_every_connection_is_held() {
    let metrics = Metrics::default();
    let (_container, database) = connected(&metrics, 2).await;
    let (service, _management, _released) = serve(database.clone(), metrics.clone(), LIMIT).await;
    let _first = database.acquire().await.unwrap();
    let _second = database.acquire().await.unwrap();

    let mut requests = JoinSet::new();
    for _ in 0..REQUESTS {
        requests.spawn(asked(format!("{service}/reads")));
    }
    let answers = requests.join_all().await;

    let refused: Vec<_> = answers
        .iter()
        .filter(|(_, _, body, _)| body["error"] == "SERVICE_BUSY")
        .collect();
    let waited = answers
        .iter()
        .filter(|(_, _, body, _)| body["error"] == "DATABASE_BUSY")
        .count();
    assert_eq!(
        refused.len(),
        REQUESTS - LIMIT as usize,
        "{:?}",
        answers
            .iter()
            .map(|(status, _, body, _)| (status, &body["error"]))
            .collect::<Vec<_>>()
    );
    assert_eq!(waited, LIMIT as usize);
    for (status, retry_after, _, took) in refused {
        assert_eq!(*status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(retry_after.as_deref(), Some("1"));
        assert!(*took < REFUSED_WITHIN, "refused after {took:?}");
    }
    let text = metrics.encode();
    assert!(text.contains("http_work_refused_total 36"), "{text}");
    assert!(text.contains("http_work_at_once_max 4"), "{text}");
    assert!(text.contains("http_work_at_once 0"), "{text}");
}

#[tokio::test]
async fn work_that_outlives_its_request_keeps_its_place_until_it_ends() {
    let metrics = Metrics::default();
    let (_container, database) = connected(&metrics, 2).await;
    let (service, _management, released) = serve(database, metrics.clone(), 1).await;

    let gone = tokio::spawn(asked(format!("{service}/outlives")));
    until("the work started", || {
        metrics.encode().contains("http_work_at_once 1")
    })
    .await;
    gone.abort();
    let _ = gone.await;
    sleep(Duration::from_millis(200)).await;

    let (status, _, body, _) = asked(format!("{service}/reads")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "SERVICE_BUSY");

    released.notify_one();
    until("the work ended", || {
        metrics.encode().contains("http_work_at_once 0")
    })
    .await;
    let (status, _, _, _) = asked(format!("{service}/reads")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_request_whose_client_went_away_gives_its_place_back() {
    let metrics = Metrics::default();
    let (_container, database) = connected(&metrics, 2).await;
    let (service, _management, _released) = serve(database.clone(), metrics.clone(), 2).await;
    let first = database.acquire().await.unwrap();
    let second = database.acquire().await.unwrap();

    let gone: Vec<_> = (0..2)
        .map(|_| tokio::spawn(asked(format!("{service}/reads"))))
        .collect();
    until("the requests wait for a connection", || {
        database.usage().pending == 2
    })
    .await;
    for request in gone {
        request.abort();
        let _ = request.await;
    }

    until("the places and the waits were given back", || {
        database.usage().pending == 0 && metrics.encode().contains("http_work_at_once 0")
    })
    .await;
    drop((first, second));
    let (status, _, _, _) = asked(format!("{service}/reads")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_caller_that_stops_waiting_for_a_connection_is_not_counted_as_waiting() {
    let metrics = Metrics::default();
    let (_container, database) = connected(&metrics, 1).await;
    let _held = database.acquire().await.unwrap();

    let waiting: Vec<_> = (0..3)
        .map(|turn| {
            let database = database.clone();
            tokio::spawn(async move {
                if turn % 2 == 0 {
                    drop(database.acquire().await);
                } else {
                    drop(database.begin().await);
                }
            })
        })
        .collect();
    until("the callers wait", || database.usage().pending == 3).await;
    for caller in waiting {
        caller.abort();
        let _ = caller.await;
    }

    assert_eq!(database.usage().pending, 0);
    assert!(
        metrics.encode().contains("db_pool_connections_pending 0"),
        "{}",
        metrics.encode()
    );
}

#[tokio::test]
async fn the_management_port_answers_while_the_service_refuses_work() {
    let metrics = Metrics::default();
    let (_container, database) = connected(&metrics, 2).await;
    let (service, management, released) = serve(database, metrics.clone(), 1).await;
    let held = tokio::spawn(asked(format!("{service}/outlives")));
    until("the work started", || {
        metrics.encode().contains("http_work_at_once 1")
    })
    .await;

    let (refused, _, _, _) = asked(format!("{service}/reads")).await;
    let (live, _, _, _) = asked(format!("{management}/health/live")).await;
    let (ready, _, _, _) = asked(format!("{management}/health/ready")).await;
    let measured = reqwest::get(format!("{management}/metrics")).await.unwrap();

    assert_eq!(refused, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(live, StatusCode::OK);
    assert_eq!(ready, StatusCode::OK);
    assert_eq!(measured.status(), StatusCode::OK);
    released.notify_one();
    assert_eq!(held.await.unwrap().0, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_worker_gets_a_connection_while_requests_fill_the_limit() {
    let metrics = Metrics::default();
    let (_container, database) = connected(&metrics, 2).await;
    let (service, _management, _released) = serve(database.clone(), metrics.clone(), 8).await;
    let mut requests = JoinSet::new();
    for _ in 0..16 {
        let service = service.clone();
        requests.spawn(async move {
            for _ in 0..25 {
                let _ = asked(format!("{service}/reads")).await;
            }
        });
    }
    until("the requests fill the limit", || {
        metrics.encode().contains("http_work_at_once 8")
    })
    .await;

    let mut longest = Duration::ZERO;
    for _ in 0..10 {
        let started = Instant::now();
        let connection = database.pool().acquire().await.unwrap();
        longest = longest.max(started.elapsed());
        drop(connection);
    }

    assert!(
        longest < WORKER_WAITS_AT_MOST,
        "a worker waited {longest:?} for a connection"
    );
    requests.join_all().await;
    assert!(
        !metrics.encode().contains("http_work_refused_total 0"),
        "no request was refused, so the limit was not full"
    );
}
