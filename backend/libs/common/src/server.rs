use std::{error::Error, net::SocketAddr, process::ExitCode, time::Instant};

use axum::{
    Json, Router,
    extract::{MatchedPath, Request, State},
    http::{
        HeaderValue, StatusCode,
        header::{CONTENT_TYPE, RETRY_AFTER},
    },
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::get,
};
use opentelemetry::global;
use opentelemetry_http::HeaderExtractor;
use serde_json::json;
use tokio::{net::TcpListener, sync::watch};
use tracing::{Instrument, error, field::Empty, info, info_span};
use tracing_opentelemetry::OpenTelemetrySpanExt;

use crate::{
    config,
    database::{self, Busy, Database},
    error::{Refusal, default_error},
    metrics::Metrics,
    observability,
    service_identity::{self, Guard},
    work::{self, Limit, WORK_AT_ONCE},
};

pub const SERVICE_PORT: u16 = 8080;
pub const MANAGEMENT_PORT: u16 = 9080;

pub struct App {
    pub service: Router,
    pub management: Router,
}

impl App {
    pub fn new(routes: Router, metrics: Metrics) -> Self {
        Self::build(routes, metrics, None)
    }

    pub fn with_database(routes: Router, metrics: Metrics, database: Database) -> Self {
        Self::build(routes, metrics, Some(database))
    }

    fn build(routes: Router, metrics: Metrics, database: Option<Database>) -> Self {
        let service = routes
            .fallback(not_found)
            .method_not_allowed_fallback(method_not_allowed)
            .layer(from_fn_with_state(
                (metrics.clone(), database.clone()),
                observe,
            ));
        let management = management(metrics, database);
        Self {
            service,
            management,
        }
    }
}

fn management(metrics: Metrics, database: Option<Database>) -> Router {
    Router::new()
        .route("/health", get(health).with_state(database.clone()))
        .route("/health/live", get(up))
        .route("/health/ready", get(health).with_state(database))
        .route("/metrics", get(prometheus))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .with_state(metrics)
}

pub fn run(
    service: &'static str,
    app: impl AsyncFnOnce(Metrics) -> Result<App, Box<dyn Error>>,
) -> ExitCode {
    until_terminated(service, async {
        let metrics = Metrics::default();
        let guard = Guard::from_env(service, &metrics)?;
        let work_at_once = config::count_or("WORK_AT_ONCE", WORK_AT_ONCE)?;
        let app = app(metrics.clone()).await?;
        let requests = at_most(
            service_identity::guard(app.service, guard),
            work_at_once,
            &metrics,
        );
        serve(service, Some(requests), app.management).await
    })
}

pub fn work(
    service: &'static str,
    work: impl AsyncFnOnce(Metrics) -> Result<Database, Box<dyn Error>>,
) -> ExitCode {
    until_terminated(service, async {
        let metrics = Metrics::default();
        let database = work(metrics.clone()).await?;
        serve(service, None, management(metrics, Some(database))).await
    })
}

fn until_terminated(
    service: &'static str,
    serving: impl Future<Output = Result<(), Box<dyn Error>>>,
) -> ExitCode {
    let telemetry = match observability::init(service) {
        Ok(telemetry) => telemetry,
        Err(failure) => {
            eprintln!("{service} did not start its telemetry: {failure}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(failure) => {
            error!(error = %failure, "{service} did not start its runtime");
            return ExitCode::FAILURE;
        }
    };
    let served = runtime.block_on(serving);
    drop(runtime);
    let code = match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            error!(error = %failure, "{service} stopped");
            ExitCode::FAILURE
        }
    };
    drop(telemetry);
    code
}

pub fn once(
    service: &'static str,
    command: &'static str,
    task: impl AsyncFnOnce(Metrics) -> Result<(), Box<dyn Error>>,
) -> ExitCode {
    let telemetry = match observability::init(service) {
        Ok(telemetry) => telemetry,
        Err(failure) => {
            eprintln!("{service} {command} did not start its telemetry: {failure}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(failure) => {
            error!(error = %failure, "{service} {command} did not start its runtime");
            return ExitCode::FAILURE;
        }
    };
    let done = runtime.block_on(task(Metrics::default()));
    drop(runtime);
    let code = match done {
        Ok(()) => {
            info!("{service} {command} ended");
            ExitCode::SUCCESS
        }
        Err(failure) => {
            error!(error = %failure, "{service} {command} failed");
            ExitCode::FAILURE
        }
    };
    drop(telemetry);
    code
}

async fn serve(
    service: &'static str,
    requests: Option<Router>,
    management: Router,
) -> Result<(), Box<dyn Error>> {
    let requests = match requests {
        Some(requests) => Some((listen_on(SERVICE_PORT).await?, requests)),
        None => None,
    };
    let managed = listen_on(MANAGEMENT_PORT).await?;
    let (stop, stopping) = watch::channel(false);
    tokio::spawn(async move {
        terminated().await;
        let _ = stop.send(true);
    });
    info!(
        port = requests.as_ref().map(|_| SERVICE_PORT),
        management_port = MANAGEMENT_PORT,
        "{service} started"
    );
    let answering = stopping.clone();
    let served = async move {
        match requests {
            Some((listener, requests)) => answer(listener, requests, answering).await,
            None => Ok(()),
        }
    };
    let (served, managed) = tokio::join!(served, answer(managed, management, stopping));
    served?;
    managed?;
    info!("{service} stopped");
    Ok(())
}

pub async fn answer(
    listener: TcpListener,
    routes: Router,
    mut stopping: watch::Receiver<bool>,
) -> std::io::Result<()> {
    axum::serve(listener, routes.into_make_service())
        .with_graceful_shutdown(async move {
            let _ = stopping.wait_for(|stopped| *stopped).await;
        })
        .await
}

async fn listen_on(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], port))).await
}

pub async fn terminated() {
    let interrupted = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let killed = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut terminate) => {
                terminate.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let killed = std::future::pending::<()>();
    tokio::select! {
        () = interrupted => {}
        () = killed => {}
    }
}

async fn observe(
    State((metrics, database)): State<(Metrics, Option<Database>)>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method().clone();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned());
    let parent = global::get_text_map_propagator(|propagator| {
        propagator.extract(&HeaderExtractor(request.headers()))
    });
    let span = info_span!(
        "http server",
        otel.name = %match &route {
            Some(route) => format!("{method} {route}"),
            None => method.to_string(),
        },
        otel.kind = "server",
        http.request.method = %method,
        http.route = route.as_deref().unwrap_or_default(),
        url.path = request.uri().path(),
        http.response.status_code = Empty,
        otel.status_code = Empty,
    );
    let _ = span.set_parent(parent);
    let started = Instant::now();
    let (response, busy) =
        database::telling_busy(database, next.run(request).instrument(span.clone())).await;
    let response = match busy {
        Some(busy) if response.status().is_server_error() => try_again(match busy {
            Busy::Pool => DATABASE_BUSY,
            Busy::Unanswered => DATABASE_UNAVAILABLE,
            Busy::Record => RECORD_BUSY,
        }),
        _ => response,
    };
    let status = response.status();
    span.record("http.response.status_code", status.as_u16());
    if status.is_server_error() {
        span.record("otel.status_code", "error");
    }
    let uri = route.unwrap_or_else(|| {
        if status == StatusCode::NOT_FOUND {
            "NOT_FOUND"
        } else {
            "UNKNOWN"
        }
        .to_owned()
    });
    metrics.answered(&method, &uri, status, started.elapsed());
    response
}

const DATABASE_BUSY: Refusal = Refusal {
    error: "DATABASE_BUSY",
    message: "Every database connection of the service was in use. Send the request again.",
};

const DATABASE_UNAVAILABLE: Refusal = Refusal {
    error: "DATABASE_UNAVAILABLE",
    message: "The database gave the service no connection in time. Send the request again.",
};

const SERVICE_BUSY: Refusal = Refusal {
    error: "SERVICE_BUSY",
    message: "The service works on as many requests as it does at once. Send the request again.",
};

const RECORD_BUSY: Refusal = Refusal {
    error: "RECORD_BUSY",
    message: "Another request was changing the same record. Send the request again.",
};

fn try_again(refusal: Refusal) -> Response {
    let mut response = refusal.answer(StatusCode::SERVICE_UNAVAILABLE);
    response
        .headers_mut()
        .insert(RETRY_AFTER, HeaderValue::from_static("1"));
    response
}

async fn not_found(request: Request) -> Response {
    default_error(StatusCode::NOT_FOUND, request.uri().path())
}

async fn method_not_allowed(request: Request) -> Response {
    default_error(StatusCode::METHOD_NOT_ALLOWED, request.uri().path())
}

async fn up() -> Json<serde_json::Value> {
    Json(json!({"status": "UP"}))
}

async fn health(State(database): State<Option<Database>>) -> Response {
    match database {
        Some(database) if !database.is_up().await => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"status": "DOWN"})),
        )
            .into_response(),
        _ => up().await.into_response(),
    }
}

async fn prometheus(State(metrics): State<Metrics>) -> Response {
    (
        [(
            CONTENT_TYPE,
            "application/openmetrics-text; version=1.0.0; charset=utf-8",
        )],
        metrics.encode(),
    )
        .into_response()
}

pub fn at_most(service: Router, work_at_once: u32, metrics: &Metrics) -> Router {
    service.layer(from_fn_with_state(Limit::new(work_at_once, metrics), admit))
}

async fn admit(State(limit): State<Limit>, request: Request, next: Next) -> Response {
    match limit.place() {
        Some(place) => work::keeping(Some(place), next.run(request)).await,
        None => try_again(SERVICE_BUSY),
    }
}
