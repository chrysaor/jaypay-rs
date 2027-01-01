use std::{
    collections::{BTreeSet, VecDeque},
    io,
    ops::Deref,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    Json,
    body::{Body, Bytes, to_bytes},
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::{sync::Semaphore, time::sleep};

const RECORDS: &str = "/ledger/payment-records";
const REFUNDS: &str = "/ledger/refund-records";
const ENTRIES: &str = "/ledger/payment-entries";
const LIMITS: &str = "/ledger/payout-limits/";

pub type AnswerRule = Arc<dyn Fn(&mut Value) + Send + Sync>;
pub type PageRule = Arc<dyn Fn(&str, &mut Value) -> Option<StatusCode> + Send + Sync>;

pub fn went_back() -> Value {
    json!({ "error": "LEDGER_WENT_BACK", "message": "The ledger is behind this walk." })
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

    async fn pass(&self) {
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
pub struct Questions {
    pub answered: Gate,
    pub failed: Gate,
    fails_with: Arc<Mutex<Option<StatusCode>>>,
    fails_for: Arc<Mutex<BTreeSet<String>>>,
    slow_by: Arc<Mutex<Duration>>,
    asked: Arc<Mutex<Vec<Vec<String>>>>,
    rule: Arc<Mutex<Option<AnswerRule>>>,
}

pub enum LimitFault {
    AnswersInstead(StatusCode, Value),
    LosesItsAnswer,
}

#[derive(Clone, Default)]
pub struct LimitCalls {
    called: Arc<Mutex<Vec<(String, Value)>>>,
    faults: Arc<Mutex<VecDeque<LimitFault>>>,
}

struct CutOff;

impl hyper::body::Body for CutOff {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<hyper::body::Frame<Bytes>, io::Error>>> {
        Poll::Ready(Some(Err(io::ErrorKind::ConnectionReset.into())))
    }
}

impl LimitCalls {
    pub fn called(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.called.lock().unwrap())
    }

    pub fn the_next(&self, fault: LimitFault) {
        self.faults.lock().unwrap().push_back(fault);
    }

    async fn answer(&self, request: Request, next: Next) -> Response {
        let (parts, body) = request.into_parts();
        let sent = to_bytes(body, usize::MAX).await.unwrap();
        self.called.lock().unwrap().push((
            format!("{} {}", parts.method, parts.uri),
            serde_json::from_slice(&sent).unwrap_or(Value::Null),
        ));
        let fault = self.faults.lock().unwrap().pop_front();
        if let Some(LimitFault::AnswersInstead(status, answer)) = fault {
            return (status, Json(answer)).into_response();
        }
        let answer = next.run(Request::from_parts(parts, Body::from(sent))).await;
        match fault {
            Some(_) => Response::new(Body::new(CutOff)),
            None => answer,
        }
    }
}

#[derive(Clone, Default)]
pub struct Faults {
    pub limits: LimitCalls,
    payments: Questions,
    pub refunds: Questions,
    pub page_answered: Gate,
    pub page_failed: Gate,
    page_rule: Arc<Mutex<Option<PageRule>>>,
    walked: Arc<Mutex<Vec<String>>>,
    page_slow_by: Arc<Mutex<Duration>>,
}

impl Deref for Faults {
    type Target = Questions;

    fn deref(&self) -> &Questions {
        &self.payments
    }
}

fn debits_named(sent: &Value) -> Vec<String> {
    sent["debitRequestIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap().to_owned())
        .collect()
}

fn refunds_named(sent: &Value) -> Vec<String> {
    sent["refunds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|refund| refund["refundId"].as_str().unwrap().to_owned())
        .collect()
}

impl Questions {
    pub fn fail_with(&self, status: Option<StatusCode>) {
        *self.fails_with.lock().unwrap() = status;
    }

    pub fn fail_for(&self, named: impl IntoIterator<Item = String>) {
        *self.fails_for.lock().unwrap() = named.into_iter().collect();
    }

    pub fn take(&self, each: Duration) {
        *self.slow_by.lock().unwrap() = each;
    }

    pub fn asked(&self) -> Vec<Vec<String>> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }

    pub fn answers_follow(&self, rule: impl Fn(&mut Value) + Send + Sync + 'static) {
        *self.rule.lock().unwrap() = Some(Arc::new(rule));
    }

    pub fn answers_are_right(&self) {
        *self.rule.lock().unwrap() = None;
    }

    async fn answer(
        &self,
        request: Request,
        next: Next,
        named: fn(&Value) -> Vec<String>,
    ) -> Response {
        let (parts, body) = request.into_parts();
        let sent = to_bytes(body, usize::MAX).await.unwrap();
        let named = named(&serde_json::from_slice(&sent).unwrap());
        self.asked.lock().unwrap().push(named.clone());
        let each = *self.slow_by.lock().unwrap();
        sleep(each).await;
        let failing = *self.fails_with.lock().unwrap();
        if let Some(status) = failing {
            self.failed.pass().await;
            return status.into_response();
        }
        if named
            .iter()
            .any(|id| self.fails_for.lock().unwrap().contains(id))
        {
            self.failed.pass().await;
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        let answer = next.run(Request::from_parts(parts, Body::from(sent))).await;
        self.answered.pass().await;
        let rule = self.rule.lock().unwrap().clone();
        let Some(rule) = rule else {
            return answer;
        };
        let status = answer.status();
        let sent = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
        let mut answer: Value = serde_json::from_slice(&sent).unwrap();
        rule(&mut answer);
        (status, Json(answer)).into_response()
    }
}

impl Faults {
    pub fn pages_follow(
        &self,
        rule: impl Fn(&str, &mut Value) -> Option<StatusCode> + Send + Sync + 'static,
    ) {
        *self.page_rule.lock().unwrap() = Some(Arc::new(rule));
    }

    pub fn pages_are_right(&self) {
        *self.page_rule.lock().unwrap() = None;
    }

    pub fn pages_take(&self, each: Duration) {
        *self.page_slow_by.lock().unwrap() = each;
    }

    pub fn walked(&self) -> Vec<String> {
        std::mem::take(&mut self.walked.lock().unwrap())
    }

    async fn entries(&self, request: Request, next: Next) -> Response {
        let query = request.uri().query().unwrap_or_default().to_owned();
        self.walked.lock().unwrap().push(query.clone());
        let each = *self.page_slow_by.lock().unwrap();
        sleep(each).await;
        let answer = next.run(request).await;
        self.page_answered.pass().await;
        let rule = self.page_rule.lock().unwrap().clone();
        let Some(rule) = rule else {
            return answer;
        };
        let status = answer.status();
        let sent = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
        let mut page: Value = serde_json::from_slice(&sent).unwrap();
        let status = rule(&query, &mut page).unwrap_or(status);
        if status.is_server_error() {
            self.page_failed.pass().await;
        }
        (status, Json(page)).into_response()
    }
}

pub async fn with_faults(State(faults): State<Faults>, request: Request, next: Next) -> Response {
    if request.uri().path() == RECORDS {
        return faults.payments.answer(request, next, debits_named).await;
    }
    if request.uri().path() == REFUNDS {
        return faults.refunds.answer(request, next, refunds_named).await;
    }
    if request.uri().path().starts_with(LIMITS) {
        return faults.limits.answer(request, next).await;
    }
    if request.uri().path() == ENTRIES {
        return faults.entries(request, next).await;
    }
    next.run(request).await
}
