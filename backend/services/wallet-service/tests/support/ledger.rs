use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use axum::{
    Json,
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
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::Semaphore;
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

#[derive(Clone, Default)]
pub struct Faults {
    pub steps: Gate,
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
