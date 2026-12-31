use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use jaypay_common::{
    database::Database,
    http_client::Url,
    metrics::Metrics,
    server::App,
    service_identity::{Guard, TOKEN_HEADER, Verifier, guard},
};
use serde_json::{Value, json};

use super::{serve, url};

const REMITTANCE: &str = "remittance-service";
pub const TRANSFER: &str = "/banking/firmbanking/request";
const PROOF: &str = "/remittance/transfer-proof";

#[derive(Clone)]
pub struct Remittance {
    pub proofs: Url,
    approved: Arc<Mutex<HashMap<String, Value>>>,
    approves_what_is_sent: Arc<AtomicBool>,
}

#[derive(Clone)]
struct Sender {
    remittance: Remittance,
    transfers: String,
    token: HeaderValue,
    client: reqwest::Client,
}

impl Remittance {
    pub async fn start() -> Self {
        let approved = Arc::<Mutex<HashMap<String, Value>>>::default();
        let kept = approved.clone();
        let proves = move |axum::Json(asked): axum::Json<Value>| async move {
            let proof = asked["remittanceId"]
                .as_str()
                .and_then(|id| kept.lock().unwrap().get(id).cloned());
            match proof {
                Some(proof) => axum::Json(proof).into_response(),
                None => StatusCode::NOT_FOUND.into_response(),
            }
        };
        Self {
            proofs: url(serve(Router::new().route(PROOF, axum::routing::post(proves))).await),
            approved,
            approves_what_is_sent: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn approved(&self) -> usize {
        self.approved.lock().unwrap().len()
    }

    pub fn approve(&self, request_id: &str, bank: &str, account: &str, amount: i64) {
        let id = remittance_of(request_id).unwrap();
        self.approved.lock().unwrap().insert(
            id.to_owned(),
            json!({
                "remittanceId": id, "requestId": request_id, "destinationBank": bank,
                "destinationAccount": account, "amount": amount
            }),
        );
    }

    pub fn approve_nothing_more(&self) {
        self.approves_what_is_sent.store(false, Ordering::SeqCst);
    }

    fn approves(&self, transfer: &Value) {
        if !self.approves_what_is_sent.load(Ordering::SeqCst) {
            return;
        }
        let terms = (
            transfer["requestId"].as_str(),
            transfer["toBankName"].as_str(),
            transfer["toBankAccountNumber"].as_str(),
            transfer["moneyAmount"].as_i64(),
        );
        let (Some(request_id), Some(bank), Some(account), Some(amount)) = terms else {
            return;
        };
        let Some(id) = remittance_of(request_id) else {
            return;
        };
        self.approved
            .lock()
            .unwrap()
            .entry(id.to_owned())
            .or_insert_with(|| {
                json!({
                    "remittanceId": id, "requestId": request_id, "destinationBank": bank,
                    "destinationAccount": account, "amount": amount
                })
            });
    }

    pub async fn in_front_of(
        &self,
        routes: Router,
        database: &Database,
        verifier: Verifier,
        token: HeaderValue,
    ) -> Router {
        let metrics = Metrics::default();
        let proven = Guard::proven(banking_service::NAME, &metrics, verifier);
        let app = App::with_database(routes.clone(), metrics, database.clone());
        let transfers = serve(guard(app.service, proven)).await;
        let sender = Sender {
            remittance: self.clone(),
            transfers: format!("http://{transfers}{TRANSFER}"),
            token,
            client: reqwest::Client::new(),
        };
        routes.layer(middleware::from_fn_with_state(sender, sent_by_remittance))
    }
}

pub fn remittance_of(request_id: &str) -> Option<&str> {
    request_id
        .strip_prefix("remittance-")
        .and_then(|id| id.strip_suffix("-transfer"))
}

async fn sent_by_remittance(
    State(sender): State<Sender>,
    request: Request,
    next: Next,
) -> Response {
    if request.uri().path() != TRANSFER {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    if let Ok(transfer) = serde_json::from_slice::<Value>(&body) {
        sender.remittance.approves(&transfer);
    }
    let mut headers = parts.headers;
    for hop in ["host", "content-length", "x-jaypay-service"] {
        headers.remove(hop);
    }
    headers.insert("x-jaypay-service", REMITTANCE.parse().unwrap());
    headers.insert(TOKEN_HEADER, sender.token.clone());
    let answer = sender
        .client
        .post(&sender.transfers)
        .headers(headers)
        .body(body)
        .send()
        .await
        .unwrap();
    let status = answer.status();
    let kind = answer.headers().get("content-type").cloned();
    let body = answer.bytes().await.unwrap();
    let mut response = (status, body).into_response();
    match kind {
        Some(kind) => response.headers_mut().insert("content-type", kind),
        None => response.headers_mut().remove("content-type"),
    };
    response
}
