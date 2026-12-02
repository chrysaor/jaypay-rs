#![allow(dead_code)]

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{http_client::Url, metrics::Metrics, server::App};
use serde_json::{Value, json};
use tokio::net::TcpListener;

pub const SUM: &str = "/money/aggregation/get-money-sum-by-address";

#[derive(Default)]
struct Answers {
    members: HashMap<String, Vec<String>>,
    balances: HashMap<String, i64>,
    membership_answers: Option<(StatusCode, String)>,
    money_answers: Option<(StatusCode, String)>,
    membership_paths: Vec<String>,
    money_requests: Vec<Value>,
    traceparents: Vec<String>,
}

#[derive(Clone, Default)]
pub struct Services(Arc<Mutex<Answers>>);

impl Services {
    pub fn member(&self, address: &str, membership_id: &str, balance: i64) -> &Self {
        let mut answers = self.0.lock().unwrap();
        answers
            .members
            .entry(address.to_owned())
            .or_default()
            .push(membership_id.to_owned());
        answers.balances.insert(membership_id.to_owned(), balance);
        self
    }

    pub fn membership_answers(&self, status: StatusCode, body: &str) {
        self.0.lock().unwrap().membership_answers = Some((status, body.to_owned()));
    }

    pub fn money_answers(&self, status: StatusCode, body: &str) {
        self.0.lock().unwrap().money_answers = Some((status, body.to_owned()));
    }

    pub fn recover(&self) {
        let mut answers = self.0.lock().unwrap();
        answers.membership_answers = None;
        answers.money_answers = None;
    }

    pub fn membership_paths(&self) -> Vec<String> {
        self.0.lock().unwrap().membership_paths.clone()
    }

    pub fn money_requests(&self) -> Vec<Value> {
        self.0.lock().unwrap().money_requests.clone()
    }

    pub fn traceparents(&self) -> Vec<String> {
        self.0.lock().unwrap().traceparents.clone()
    }

    pub async fn start(&self) -> Url {
        let router = Router::new()
            .route("/memberships/address/{address}", get(members_at))
            .route("/money/member-money", post(member_money))
            .with_state(self.clone());
        Url::parse(&format!("http://{}", serve(router).await)).unwrap()
    }
}

async fn members_at(
    State(services): State<Services>,
    Path(address): Path<String>,
    request: Request,
) -> Response {
    let mut answers = services.0.lock().unwrap();
    answers
        .membership_paths
        .push(request.uri().path().to_owned());
    if let Some(traceparent) = request.headers().get("traceparent") {
        answers
            .traceparents
            .push(traceparent.to_str().unwrap().to_owned());
    }
    if let Some((status, body)) = answers.membership_answers.clone() {
        return (status, [("content-type", "application/json")], body).into_response();
    }
    let members: Vec<Value> = answers
        .members
        .get(&address)
        .into_iter()
        .flatten()
        .map(|id| json!({"membershipId": id, "name": "member", "address": address, "email": "member@example.com", "isValid": true, "isCorp": false}))
        .collect();
    Json(members).into_response()
}

async fn member_money(State(services): State<Services>, Json(request): Json<Value>) -> Response {
    let mut answers = services.0.lock().unwrap();
    answers.money_requests.push(request.clone());
    if let Some((status, body)) = answers.money_answers.clone() {
        return (status, [("content-type", "application/json")], body).into_response();
    }
    let money: Vec<Value> = request["targetMembershipIds"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let id = id.as_str().unwrap();
            json!({"memberMoneyId": index + 1, "membershipId": id, "balance": answers.balances.get(id).copied().unwrap_or(0)})
        })
        .collect();
    Json(money).into_response()
}

pub async fn serve(router: Router) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

pub struct Aggregation {
    pub service: String,
    pub management: String,
    client: reqwest::Client,
}

impl Aggregation {
    pub async fn start(membership: Url, money: Url) -> Self {
        let metrics = Metrics::default();
        let routes = money_aggregation_service::router(membership, money, metrics.clone()).unwrap();
        let app = App::new(routes, metrics);
        Self {
            service: format!("http://{}", serve(app.service).await),
            management: format!("http://{}", serve(app.management).await),
            client: reqwest::Client::new(),
        }
    }

    pub async fn sum(&self, body: Value) -> (StatusCode, String) {
        let response = self
            .client
            .post(format!("{}{SUM}", self.service))
            .json(&body)
            .send()
            .await
            .unwrap();
        (response.status(), response.text().await.unwrap())
    }

    pub async fn send(&self, request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let response = request.send().await.unwrap();
        let status = response.status();
        let body = response.json().await.unwrap_or(Value::Null);
        (status, body)
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }
}

pub fn assert_default_error(body: &Value, status: u16, error: &str, path: &str) {
    assert_eq!(body["status"], status, "{body}");
    assert_eq!(body["error"], error, "{body}");
    assert_eq!(body["path"], path, "{body}");
    assert!(body["timestamp"].is_string(), "{body}");
    assert_eq!(body.as_object().unwrap().len(), 4, "{body}");
}
