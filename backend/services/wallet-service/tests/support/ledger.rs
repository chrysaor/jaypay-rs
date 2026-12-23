use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{Method, StatusCode},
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
        banking::BankingService,
        flow::Flow,
        membership::MembershipService,
        persistence::{PgMoney, migrations},
        recharge::{Recharge, RechargeTiming},
        web::{TopUps, top_up_routes},
    },
    application::MoneyService,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::{sync::Semaphore, time::sleep};
use wallet_service::{NAME, adapter::ledger::Ledger};

use super::{Postgres, serve};

const NOWHERE: &str = "http://127.0.0.1:9";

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

const RECORDS: &str = "/ledger/top-up-records";
const ENTRIES: &str = "/ledger/top-up-entries";

#[derive(Clone, Default)]
pub struct Reads {
    pub asked: Gate,
    pub answered: Gate,
    records_fail: Arc<AtomicBool>,
    entries_fail: Arc<AtomicBool>,
    failing_for: Arc<Mutex<BTreeSet<String>>>,
    slow_by: Arc<Mutex<Duration>>,
    watermark: Arc<Mutex<Option<u64>>>,
    records: Arc<AtomicUsize>,
    entries: Arc<AtomicUsize>,
}

impl Reads {
    pub fn records_fail(&self, fail: bool) {
        self.records_fail.store(fail, Ordering::SeqCst);
    }

    pub fn entries_fail(&self, fail: bool) {
        self.entries_fail.store(fail, Ordering::SeqCst);
    }

    pub fn fail_for(&self, request_ids: &[String]) {
        *self.failing_for.lock().unwrap() = request_ids.iter().cloned().collect();
    }

    pub fn take(&self, each: Duration) {
        *self.slow_by.lock().unwrap() = each;
    }

    pub fn tell_the_watermark(&self, watermark: Option<u64>) {
        *self.watermark.lock().unwrap() = watermark;
    }

    pub fn asked_for_records(&self) -> usize {
        self.records.load(Ordering::SeqCst)
    }

    pub fn asked_for_entries(&self) -> usize {
        self.entries.load(Ordering::SeqCst)
    }

    async fn read(&self, request: Request, next: Next) -> Response {
        let of_records = request.uri().path() == RECORDS;
        let (asked, fails) = if of_records {
            (&self.records, &self.records_fail)
        } else {
            (&self.entries, &self.entries_fail)
        };
        asked.fetch_add(1, Ordering::SeqCst);
        let (parts, body) = request.into_parts();
        let sent = to_bytes(body, usize::MAX).await.unwrap();
        let named = String::from_utf8_lossy(&sent).into_owned();
        let each = *self.slow_by.lock().unwrap();
        sleep(each).await;
        let refused = self
            .failing_for
            .lock()
            .unwrap()
            .iter()
            .any(|id| named.contains(id.as_str()));
        if refused || fails.load(Ordering::SeqCst) {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        self.asked.pass().await;
        let answer = next.run(Request::from_parts(parts, Body::from(sent))).await;
        self.answered.pass().await;
        let Some(watermark) = *self.watermark.lock().unwrap() else {
            return answer;
        };
        let status = answer.status();
        let told = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
        let mut told: Value = serde_json::from_slice(&told).unwrap();
        told["watermark"] = json!(watermark.to_string());
        (status, Json(told)).into_response()
    }
}

#[derive(Clone, Default)]
pub struct Faults {
    pub steps: Gate,
    pub reads: Reads,
    lose_the_next_answer: Arc<AtomicBool>,
    refuse_the_next_step: Arc<AtomicBool>,
}

impl Faults {
    pub fn lose_the_next_answer(&self) {
        self.lose_the_next_answer.store(true, Ordering::SeqCst);
    }

    pub fn refuse_the_next_step(&self) {
        self.refuse_the_next_step.store(true, Ordering::SeqCst);
    }
}

async fn with_faults(State(faults): State<Faults>, request: Request, next: Next) -> Response {
    if [RECORDS, ENTRIES].contains(&request.uri().path()) {
        return faults.reads.read(request, next).await;
    }
    if request.method() != Method::POST || !request.uri().path().starts_with("/ledger/top-ups/") {
        return next.run(request).await;
    }
    faults.steps.pass().await;
    if faults.refuse_the_next_step.swap(false, Ordering::SeqCst) {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error": "TOP_UP_STEP_REFUSED"})),
        )
            .into_response();
    }
    let answer = next.run(request).await;
    if faults.lose_the_next_answer.swap(false, Ordering::SeqCst) {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    answer
}

pub struct MoneyLedger {
    pub url: String,
    pub pool: PgPool,
    pub faults: Faults,
    pub ledger: Ledger,
}

impl MoneyLedger {
    pub async fn start(postgres: &Postgres) -> Self {
        let wallet = postgres.database(&Metrics::default()).await;
        for statement in ["CREATE DATABASE money", "CREATE ROLE money_service NOLOGIN"] {
            sqlx::query(statement).execute(wallet.pool()).await.unwrap();
        }
        let database = Database::connect(&postgres.url("money"), None, &Metrics::default())
            .await
            .unwrap();
        database.migrate(migrations()).await.unwrap();
        let pool = database.pool().clone();
        let client = HttpClient::new("money-service", Metrics::default(), REQUEST_TIMEOUT).unwrap();
        let nowhere = Url::parse(NOWHERE).unwrap();
        let (events, _waiting) = FlowEvents::waiting();
        let flow = Flow::new(events);
        let money = MoneyService::new(
            PgMoney::new(
                database,
                Recharge::new(RechargeTiming::default(), flow.clone(), pool.clone()),
                None,
            ),
            MembershipService::new(client.clone(), nowhere.clone()),
            BankingService::new(client, nowhere),
            flow,
        );
        let faults = Faults::default();
        let url = serve(
            top_up_routes(Arc::new(TopUps {
                money: Arc::new(money),
                open: true,
            }))
            .layer(middleware::from_fn_with_state(faults.clone(), with_faults)),
        )
        .await;
        Self {
            ledger: asking(&url),
            url,
            pool,
            faults,
        }
    }
}
