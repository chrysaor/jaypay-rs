use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    Json,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::{sync::Semaphore, time::sleep};

const RECORDS: &str = "/ledger/payment-records";
const ENTRIES: &str = "/ledger/payment-entries";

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
pub struct Faults {
    pub answered: Gate,
    fails_with: Arc<Mutex<Option<StatusCode>>>,
    fails_for: Arc<Mutex<BTreeSet<String>>>,
    slow_by: Arc<Mutex<Duration>>,
    asked: Arc<Mutex<Vec<Vec<String>>>>,
    pub page_answered: Gate,
    page_rule: Arc<Mutex<Option<PageRule>>>,
    walked: Arc<Mutex<Vec<String>>>,
    page_slow_by: Arc<Mutex<Duration>>,
}

impl Faults {
    pub fn fail_with(&self, status: Option<StatusCode>) {
        *self.fails_with.lock().unwrap() = status;
    }

    pub fn fail_for(&self, debits: impl IntoIterator<Item = String>) {
        *self.fails_for.lock().unwrap() = debits.into_iter().collect();
    }

    pub fn take(&self, each: Duration) {
        *self.slow_by.lock().unwrap() = each;
    }

    pub fn asked(&self) -> Vec<Vec<String>> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }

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
        (status, Json(page)).into_response()
    }

    async fn records(&self, request: Request, next: Next) -> Response {
        let (parts, body) = request.into_parts();
        let sent = to_bytes(body, usize::MAX).await.unwrap();
        let named: Value = serde_json::from_slice(&sent).unwrap();
        let debits: Vec<String> = named["debitRequestIds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| id.as_str().unwrap().to_owned())
            .collect();
        self.asked.lock().unwrap().push(debits.clone());
        let each = *self.slow_by.lock().unwrap();
        sleep(each).await;
        let failing = *self.fails_with.lock().unwrap();
        if let Some(status) = failing {
            return status.into_response();
        }
        if debits
            .iter()
            .any(|id| self.fails_for.lock().unwrap().contains(id))
        {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        let answer = next.run(Request::from_parts(parts, Body::from(sent))).await;
        self.answered.pass().await;
        answer
    }
}

pub async fn with_faults(State(faults): State<Faults>, request: Request, next: Next) -> Response {
    if request.uri().path() == RECORDS {
        return faults.records(request, next).await;
    }
    if request.uri().path() == ENTRIES {
        return faults.entries(request, next).await;
    }
    next.run(request).await
}
