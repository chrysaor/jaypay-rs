use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Json, Router,
    http::HeaderValue,
    response::{IntoResponse, Response},
    routing::post,
};
use banking_service::{NAME, adapter::dispatch_grant::Client, domain::payout_account::Destination};
use jaypay_common::{
    database::Database,
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, guard},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use time::{Date, Month, Time};
use tokio::sync::Barrier;
use uuid::Uuid;

use super::{self as support, Banking, Postgres, clock::Clock, identity::callers};

pub const PREPARE: &str = "/banking/payout-batches/prepare";
pub const INQUIRE: &str = "/banking/payout-batches/inquire";
pub const GRANT: &str = "/ledger/payout-batches/dispatch-grants";
pub const PAYOUT_DAY: Date = match Date::from_calendar_date(2027, Month::January, 14) {
    Ok(day) => day,
    Err(_) => panic!("the day is in the calendar"),
};
pub const TEN: Time = match Time::from_hms(10, 0, 0) {
    Ok(ten) => ten,
    Err(_) => panic!("ten is a time of day"),
};
pub const INCARNATION: &str = "11111111-1111-4111-8111-111111111111";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ledger {
    Grants,
    GrantedAt(i64),
    GrantsAnotherCall,
    GrantsWithoutTheReservation,
    InquireOnly,
    Refuses,
    Unavailable,
}

#[derive(Clone)]
pub struct Sender {
    address: std::net::SocketAddr,
    console: std::net::SocketAddr,
    payment: HeaderValue,
    remittance: HeaderValue,
    asked: Arc<AtomicUsize>,
    asked_for: Arc<Mutex<Vec<Value>>>,
    ledger: Arc<Mutex<Ledger>>,
}

impl Sender {
    pub async fn start(banking: &Banking) -> Self {
        Self::on(banking, banking.database.clone(), None).await
    }

    pub async fn gated(banking: &Banking, gate: Arc<Barrier>) -> Self {
        Self::on(banking, banking.postgres.database().await, Some(gate)).await
    }

    pub async fn on(banking: &Banking, database: Database, gate: Option<Arc<Barrier>>) -> Self {
        let asked = Arc::new(AtomicUsize::new(0));
        let asked_for = Arc::new(Mutex::new(Vec::new()));
        let ledger = Arc::new(Mutex::new(Ledger::Grants));
        let (counter, kept, answers) = (asked.clone(), asked_for.clone(), ledger.clone());
        let grant = move |Json(body): Json<Value>| async move {
            counter.fetch_add(1, Ordering::SeqCst);
            kept.lock().unwrap().push(body.clone());
            if let Some(gate) = gate {
                gate.wait().await;
                gate.wait().await;
            }
            let how = *answers.lock().unwrap();
            answer(how, &body)
        };
        let metrics = Metrics::default();
        let client = Client::new(
            database,
            metrics.clone(),
            support::url(support::serve(Router::new().route(GRANT, post(grant))).await),
            support::business_zone(),
        )
        .unwrap();
        let service = banking_service::banking(
            banking.database.clone(),
            banking.members.start().await,
            banking.bank.clone(),
            metrics.clone(),
            support::TEST_TIMEOUT,
            banking.remittance.proofs.clone(),
        )
        .unwrap();
        let (verifier, remittance, payment) = callers().await;
        let routes = banking_service::router(Arc::new(service), client);
        Self {
            console: support::serve(routes.clone()).await,
            address: support::serve(guard(routes, Guard::proven(NAME, &metrics, verifier))).await,
            payment,
            remittance,
            asked,
            asked_for,
            ledger,
        }
    }

    pub fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    pub fn asked_for(&self) -> Vec<Value> {
        self.asked_for.lock().unwrap().clone()
    }

    pub fn ledger(&self, answers: Ledger) {
        *self.ledger.lock().unwrap() = answers;
    }

    pub async fn prepare(&self, body: &Value) -> StatusCode {
        self.post(PREPARE, body).await
    }

    pub async fn inquire(&self, body: &Value) -> StatusCode {
        self.post(INQUIRE, &json!({"batchId": body["batchId"]}))
            .await
    }

    pub fn cancel_requests(&self, batch: &Value) -> String {
        format!(
            "http://{}/banking/payout-batches/{}/cancel-requests",
            self.console,
            batch["batchId"].as_str().unwrap()
        )
    }

    pub async fn ask_to_cancel(
        &self,
        staff: &str,
        batch: &Value,
        body: &Value,
    ) -> (StatusCode, Value) {
        answered(
            reqwest::Client::new()
                .post(self.cancel_requests(batch))
                .header("x-jaypay-staff", staff)
                .json(body),
        )
        .await
    }

    pub async fn asked_to_cancel(&self, batch: &Value) -> (StatusCode, Value) {
        answered(reqwest::Client::new().get(self.cancel_requests(batch))).await
    }

    pub async fn post(&self, path: &str, body: &Value) -> StatusCode {
        self.sent_by("payment-service", self.payment.clone(), path, body)
            .await
    }

    pub async fn post_as_remittance(&self, path: &str, body: &Value) -> StatusCode {
        self.sent_by("remittance-service", self.remittance.clone(), path, body)
            .await
    }

    async fn sent_by(
        &self,
        caller: &str,
        proof: HeaderValue,
        path: &str,
        body: &Value,
    ) -> StatusCode {
        reqwest::Client::new()
            .post(format!("http://{}{path}", self.address))
            .header("x-jaypay-service", caller)
            .header(TOKEN_HEADER, proof)
            .json(body)
            .send()
            .await
            .unwrap()
            .status()
    }
}

pub async fn answered(request: reqwest::RequestBuilder) -> (StatusCode, Value) {
    let answer = request.send().await.unwrap();
    let status = answer.status();
    let body = answer.text().await.unwrap();
    (status, serde_json::from_str(&body).unwrap_or(Value::Null))
}

fn answer(how: Ledger, body: &Value) -> Response {
    let mut granted = json!({
        "callId": body["callId"], "attemptKey": body["attemptKey"],
        "decision": "GRANTED_NOW", "controlRevision": body["controlRevision"],
    });
    match how {
        Ledger::Grants => {}
        Ledger::GrantedAt(revision) => granted["controlRevision"] = revision.into(),
        Ledger::GrantsAnotherCall => granted["callId"] = Uuid::new_v4().to_string().into(),
        Ledger::GrantsWithoutTheReservation => {
            granted.as_object_mut().unwrap().remove("controlRevision");
        }
        Ledger::InquireOnly => {
            granted = json!({
                "callId": body["callId"], "attemptKey": body["attemptKey"],
                "decision": "INQUIRE_ONLY",
            });
        }
        Ledger::Refuses => return StatusCode::CONFLICT.into_response(),
        Ledger::Unavailable => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
    Json(granted).into_response()
}

pub fn batch(amount: i64) -> Value {
    json!({
        "batchId": Uuid::now_v7().to_string(), "merchantId": "1",
        "payoutDay": PAYOUT_DAY.to_string(),
        "amount": amount, "currency": "KRW",
        "controlIncarnation": INCARNATION, "controlRevision": 4,
    })
}

pub fn terms_of(batch: &Value) -> Value {
    let mut terms = batch.clone();
    terms.as_object_mut().unwrap().remove("payoutDay");
    terms
}

pub fn key_of(batch: &Value) -> String {
    format!("payout-batch-{}", batch["batchId"].as_str().unwrap())
}

pub async fn designated(banking: &Banking, number: &str, eligible_in: &str) -> i64 {
    let destination = Destination::named("004", number).unwrap();
    let mut tx = banking.database.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('1', 292))")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO merchant_bank_account (merchant_id, bank_code, account_number)
         VALUES (1, '004', $1) ON CONFLICT DO NOTHING",
    )
    .bind(destination.account_number())
    .execute(&mut *tx)
    .await
    .unwrap();
    let account = sqlx::query_scalar(
        "INSERT INTO payout_designation
             (merchant_id, revision, account_id, holder_business_number, source, actor, designated_at, eligible_at)
         SELECT 1, (SELECT count(*) + 1 FROM payout_designation WHERE merchant_id = 1), account_id,
                '0000000017', 'MERCHANT', '1', now() - interval '30 days', now() + $2::interval
         FROM merchant_bank_account WHERE merchant_id = 1 AND account_number = $1 RETURNING account_id",
    )
    .bind(destination.account_number())
    .bind(eligible_in)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    account
}

pub async fn register(banking: &Banking, number: &str) -> i64 {
    designated(banking, number, "-1 day").await
}

pub async fn on_the_payout_day() -> (Banking, Clock) {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    database.migrate(postgres.migrations()).await.unwrap();
    let clock = Clock::showing(&database, support::business_zone(), PAYOUT_DAY, TEN).await;
    (Banking::start_on(postgres).await, clock)
}

pub async fn registered() -> Banking {
    let (banking, _) = on_the_payout_day().await;
    assert_eq!(register(&banking, "1001").await, 1);
    banking
}

pub async fn paid_to(banking: &Banking) -> Vec<(String, String, i64)> {
    sqlx::query_as(
        "SELECT request_id, to_account, amount FROM pretend_bank_received_transfer
         ORDER BY transaction_number",
    )
    .fetch_all(banking.database.pool())
    .await
    .unwrap()
}

pub async fn attempts(banking: &Banking) -> Vec<(String, i64, i64)> {
    sqlx::query_as(
        "SELECT attempt_key, account_id, amount FROM payout_batch_attempt ORDER BY recorded_at",
    )
    .fetch_all(banking.database.pool())
    .await
    .unwrap()
}

pub async fn evidence(banking: &Banking, batch: &Value) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT answer FROM payout_batch_bank_evidence e JOIN payout_batch_attempt a USING (batch_id)
         WHERE a.attempt_key = $1 ORDER BY evidence_id",
    )
    .bind(key_of(batch))
    .fetch_all(banking.database.pool())
    .await
    .unwrap()
}

pub async fn queued(banking: &Banking) -> Vec<(String, String, Option<bool>)> {
    sqlx::query_as(
        "SELECT a.attempt_key, d.kind, d.of_the_account
         FROM payout_batch_delivery d JOIN payout_batch_attempt a USING (batch_id)
         ORDER BY d.queued_at, d.kind",
    )
    .fetch_all(banking.database.pool())
    .await
    .unwrap()
}

pub async fn wait_for_claims(barrier: &mut sqlx::PgConnection, count: i64) {
    loop {
        let waiting: i64 = sqlx::query_scalar(
            "WITH blocked AS (SELECT DISTINCT pid FROM pg_locks WHERE NOT granted \
             AND pg_backend_pid() = ANY(pg_blocking_pids(pid))) \
             SELECT count(DISTINCT pid) FROM pg_locks WHERE NOT granted AND \
             (pid IN (SELECT pid FROM blocked) OR (locktype = 'advisory' AND \
             pg_blocking_pids(pid) && ARRAY(SELECT pid FROM blocked)))",
        )
        .fetch_one(&mut *barrier)
        .await
        .unwrap();
        if waiting == count {
            return;
        }
        tokio::task::yield_now().await;
    }
}
