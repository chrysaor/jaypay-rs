use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use axum::{
    Json,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use jaypay_common::{
    database::Database,
    flow::FlowEvents,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
};
use money_service::{
    adapter::{
        flow::Flow,
        membership::MembershipService,
        persistence::{PgMoney, migrations},
        web::{remittance_routes, routes},
    },
    application::MoneyService,
};
use remittance_service::{NAME, adapter::ledger::Ledger};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Semaphore;

use super::{Postgres, serve};

pub const NEW_ENTRIES: &str = "/ledger/new-remittance-entries";
pub const BY_ID: &str = "/ledger/remittance-entries-by-id";
pub const OLD_ENTRIES: &str = "/ledger/remittance-entries";

pub fn asking(base: &str) -> Ledger {
    Ledger::new(
        HttpClient::new(NAME, Metrics::default(), REQUEST_TIMEOUT).unwrap(),
        Url::parse(base).unwrap(),
    )
}

#[derive(Clone)]
pub struct Gate {
    held: Arc<AtomicBool>,
    reached: Arc<Semaphore>,
    open: Arc<Semaphore>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            held: Arc::default(),
            reached: Arc::new(Semaphore::new(0)),
            open: Arc::new(Semaphore::new(0)),
        }
    }
}

impl Gate {
    pub fn hold_the_next(&self) {
        self.held.store(true, Ordering::SeqCst);
    }

    pub async fn pass(&self) {
        if self.held.swap(false, Ordering::SeqCst) {
            self.reached.add_permits(1);
            self.open.acquire().await.unwrap().forget();
        }
    }

    pub async fn reached(&self) {
        self.reached.acquire().await.unwrap().forget();
    }

    pub fn let_through(&self) {
        self.open.add_permits(1);
    }
}

#[derive(Clone, Default)]
pub struct Reads {
    pub asked: Gate,
    pub answered: Gate,
    pub failed: Gate,
    entries_fail: Arc<AtomicBool>,
    by_id_fail: Arc<AtomicBool>,
    walk_goes_back: Arc<AtomicBool>,
    old_entries_fail: Arc<AtomicBool>,
    old_entries_unknown: Arc<AtomicBool>,
    old_entries: Arc<AtomicUsize>,
    failing_for: Arc<Mutex<BTreeSet<String>>>,
    watermark: Arc<Mutex<Option<u64>>>,
    entries: Arc<AtomicUsize>,
    by_id: Arc<AtomicUsize>,
    answers: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Reads {
    pub fn entries_fail(&self, fail: bool) {
        self.entries_fail.store(fail, Ordering::SeqCst);
    }

    pub fn by_id_fail(&self, fail: bool) {
        self.by_id_fail.store(fail, Ordering::SeqCst);
    }

    pub fn old_entries_fail(&self, fail: bool) {
        self.old_entries_fail.store(fail, Ordering::SeqCst);
    }

    pub fn old_entries_are_unknown(&self, unknown: bool) {
        self.old_entries_unknown.store(unknown, Ordering::SeqCst);
    }

    pub fn asked_for_old_entries(&self) -> usize {
        self.old_entries.load(Ordering::SeqCst)
    }

    pub fn walk_goes_back(&self, back: bool) {
        self.walk_goes_back.store(back, Ordering::SeqCst);
    }

    pub fn fail_for(&self, ids: &[String]) {
        *self.failing_for.lock().unwrap() = ids.iter().cloned().collect();
    }

    pub fn tell_the_watermark(&self, watermark: Option<u64>) {
        *self.watermark.lock().unwrap() = watermark;
    }

    pub fn asked_for_entries(&self) -> usize {
        self.entries.load(Ordering::SeqCst)
    }

    pub fn asked_by_id(&self) -> usize {
        self.by_id.load(Ordering::SeqCst)
    }

    pub fn answers(&self) -> Vec<(String, Value)> {
        self.answers.lock().unwrap().clone()
    }

    async fn read(&self, request: Request, next: Next) -> Response {
        let path = request.uri().path().to_owned();
        let (asked, fails) = match path.as_str() {
            NEW_ENTRIES => (&self.entries, &self.entries_fail),
            OLD_ENTRIES => (&self.old_entries, &self.old_entries_fail),
            _ => (&self.by_id, &self.by_id_fail),
        };
        asked.fetch_add(1, Ordering::SeqCst);
        let (parts, body) = request.into_parts();
        let sent = to_bytes(body, usize::MAX).await.unwrap();
        let named = String::from_utf8_lossy(&sent).into_owned();
        let refused = self
            .failing_for
            .lock()
            .unwrap()
            .iter()
            .any(|id| named.contains(id.as_str()));
        if refused || fails.load(Ordering::SeqCst) {
            self.failed.pass().await;
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        if path == OLD_ENTRIES && self.old_entries_unknown.load(Ordering::SeqCst) {
            return StatusCode::NOT_FOUND.into_response();
        }
        if path == NEW_ENTRIES && self.walk_goes_back.load(Ordering::SeqCst) {
            return (
                StatusCode::CONFLICT,
                Json(json!({"error": "LEDGER_WENT_BACK"})),
            )
                .into_response();
        }
        self.asked.pass().await;
        let answer = next.run(Request::from_parts(parts, Body::from(sent))).await;
        self.answered.pass().await;
        let status = answer.status();
        let told = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
        let mut told: Value = serde_json::from_slice(&told).unwrap_or(Value::Null);
        if let Some(watermark) = (*self.watermark.lock().unwrap()).filter(|_| path == BY_ID) {
            told["watermark"] = json!(watermark.to_string());
        }
        self.answers.lock().unwrap().push((path, told.clone()));
        (status, Json(told)).into_response()
    }
}

async fn with_faults(State(reads): State<Reads>, request: Request, next: Next) -> Response {
    if [NEW_ENTRIES, BY_ID, OLD_ENTRIES].contains(&request.uri().path()) {
        return reads.read(request, next).await;
    }
    next.run(request).await
}

pub struct MoneyLedger {
    pub url: String,
    pub pool: PgPool,
    pub reads: Reads,
    pub ledger: Ledger,
    client: reqwest::Client,
}

impl MoneyLedger {
    pub async fn start(postgres: &Postgres) -> Self {
        let remittance = postgres.database().await;
        for statement in ["CREATE DATABASE money", "CREATE ROLE money_service NOLOGIN"] {
            sqlx::query(statement)
                .execute(remittance.pool())
                .await
                .unwrap();
        }
        let url = postgres.url.replace("/remittance", "/money");
        let database = Database::connect(&url, None, &Metrics::default())
            .await
            .unwrap();
        database.migrate(migrations()).await.unwrap();
        let pool = database.pool().clone();
        let client = HttpClient::new("money-service", Metrics::default(), REQUEST_TIMEOUT).unwrap();
        let members = serve(axum::Router::new().route(
            "/memberships/{id}",
            axum::routing::get(|| async { Json(json!({"valid":true})) }),
        ))
        .await;
        let (events, _waiting) = FlowEvents::waiting();
        let money = Arc::new(MoneyService::new(
            PgMoney::new(database),
            MembershipService::new(client, Url::parse(&format!("http://{members}")).unwrap()),
            Flow::new(events),
        ));
        let reads = Reads::default();
        let address = serve(
            routes(money)
                .merge(remittance_routes(pool.clone()))
                .layer(middleware::from_fn_with_state(reads.clone(), with_faults)),
        )
        .await;
        let url = format!("http://{address}");
        Self {
            ledger: asking(&url),
            url,
            pool,
            reads,
            client: reqwest::Client::new(),
        }
    }

    pub async fn done(&self, path: &str, body: Value) -> Value {
        let answer = self
            .client
            .post(format!("{}{path}", self.url))
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = answer.status();
        let told: Value = answer.json().await.unwrap_or(Value::Null);
        assert_eq!(status, StatusCode::OK, "{path} {told}");
        told
    }
}
