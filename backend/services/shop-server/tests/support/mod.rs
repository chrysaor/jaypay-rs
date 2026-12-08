#![allow(dead_code)]

use std::{
    cell::RefCell,
    collections::HashMap,
    io::Write,
    net::SocketAddr,
    sync::{Arc, Mutex, Once},
};

use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{http_client::Url, metrics::Metrics, server::App};
use serde_json::{Value, json};
use shop_server::{Settings, adapter::jaypay::ApiKey};
use tokio::net::TcpListener;
use uuid::Uuid;

pub const SHOP_URL: &str = "https://shop.example";
pub const JAYPAY_SITE: &str = "https://jaypay.example";

pub fn credential() -> String {
    format!("generated_{}", Uuid::new_v4().simple())
}

#[derive(Default)]
struct Held {
    credential: String,
    sessions: HashMap<String, Value>,
    opened: Vec<Value>,
    read: Vec<String>,
    authorizations: Vec<String>,
    answers: Option<(StatusCode, String)>,
    opens_with: Option<(String, Value)>,
}

#[derive(Clone, Default)]
pub struct JayPay(Arc<Mutex<Held>>);

impl JayPay {
    pub fn taking(credential: &str) -> Self {
        let jaypay = Self::default();
        jaypay.0.lock().unwrap().credential = credential.to_owned();
        jaypay
    }

    pub fn opened(&self) -> Vec<Value> {
        self.0.lock().unwrap().opened.clone()
    }

    pub fn read(&self) -> Vec<String> {
        self.0.lock().unwrap().read.clone()
    }

    pub fn authorizations(&self) -> Vec<String> {
        self.0.lock().unwrap().authorizations.clone()
    }

    pub fn session_of(&self, order_id: &str) -> String {
        let held = self.0.lock().unwrap();
        held.sessions
            .values()
            .find(|session| session["orderId"] == order_id)
            .unwrap_or_else(|| panic!("JayPay holds no session of {order_id}"))["sessionId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    pub fn change(&self, session_id: &str, field: &str, value: Value) {
        let mut held = self.0.lock().unwrap();
        held.sessions.get_mut(session_id).unwrap()[field] = value;
    }

    pub fn answers(&self, status: StatusCode, body: &str) {
        self.0.lock().unwrap().answers = Some((status, body.to_owned()));
    }

    pub fn opens_with(&self, field: &str, value: Value) {
        self.0.lock().unwrap().opens_with = Some((field.to_owned(), value));
    }

    pub fn recover(&self) {
        self.0.lock().unwrap().answers = None;
    }

    pub async fn start(&self) -> Url {
        let router = Router::new()
            .route("/checkout/sessions", post(open))
            .route("/checkout/sessions/{sessionId}", get(find))
            .with_state(self.clone());
        Url::parse(&format!("http://{}", serve(router).await)).unwrap()
    }
}

fn refused(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({"error": error, "message": error}))).into_response()
}

fn admitted(held: &mut Held, headers: &HeaderMap) -> Option<Response> {
    let sent = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    held.authorizations.push(sent.clone());
    if let Some((status, body)) = held.answers.clone() {
        return Some((status, [("content-type", "application/json")], body).into_response());
    }
    (sent != format!("Bearer {}", held.credential))
        .then(|| refused(StatusCode::UNAUTHORIZED, "INVALID_API_KEY"))
}

async fn open(
    State(jaypay): State<JayPay>,
    headers: HeaderMap,
    Json(order): Json<Value>,
) -> Response {
    let mut held = jaypay.0.lock().unwrap();
    held.opened.push(order.clone());
    if let Some(answer) = admitted(&mut held, &headers) {
        return answer;
    }
    let session_id = format!("cs_{}", Uuid::new_v4().simple());
    let mut session = json!({
        "sessionId": session_id,
        "merchantId": "7",
        "orderId": order["orderId"],
        "orderName": order["orderName"],
        "amount": order["amount"],
        "returnUrl": order["returnUrl"],
        "status": "OPEN",
        "paymentId": null,
        "createdAt": "2026-12-06T01:00:00Z",
        "expiresAt": "2026-12-06T01:15:00Z",
    });
    if let Some((field, value)) = held.opens_with.clone() {
        session[field] = value;
    }
    held.sessions.insert(session_id, session.clone());
    Json(session).into_response()
}

async fn find(
    State(jaypay): State<JayPay>,
    Path(session_id): Path<String>,
    request: Request,
) -> Response {
    let mut held = jaypay.0.lock().unwrap();
    held.read.push(session_id.clone());
    if let Some(answer) = admitted(&mut held, request.headers()) {
        return answer;
    }
    match held.sessions.get(&session_id) {
        Some(session) => Json(session.clone()).into_response(),
        None => refused(StatusCode::NOT_FOUND, "SESSION_NOT_FOUND"),
    }
}

pub async fn serve(router: Router) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

pub fn closed_address() -> Url {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap()
}

pub struct Shop {
    pub service: String,
    pub management: String,
    pub jaypay: JayPay,
    pub credential: String,
    client: reqwest::Client,
}

impl Shop {
    pub async fn start() -> Self {
        let credential = credential();
        let jaypay = JayPay::taking(&credential);
        let api = jaypay.start().await;
        Self::calling(api, jaypay, credential).await
    }

    pub async fn calling(jaypay_api: Url, jaypay: JayPay, credential: String) -> Self {
        let key = ApiKey::parse(&credential);
        assert!(key.is_some());
        Self::holding(jaypay_api, jaypay, credential, key).await
    }

    pub async fn without_a_key(jaypay_api: Url, jaypay: JayPay) -> Self {
        Self::holding(jaypay_api, jaypay, String::new(), None).await
    }

    async fn holding(
        jaypay_api: Url,
        jaypay: JayPay,
        credential: String,
        key: Option<ApiKey>,
    ) -> Self {
        let metrics = Metrics::default();
        let settings = Settings {
            jaypay_api,
            jaypay_site: Url::parse(JAYPAY_SITE).unwrap(),
            shop: Url::parse(SHOP_URL).unwrap(),
            key,
        };
        let app = App::new(
            shop_server::router(settings, metrics.clone()).unwrap(),
            metrics,
        );
        Self {
            service: format!("http://{}", serve(app.service).await),
            management: format!("http://{}", serve(app.management).await),
            jaypay,
            credential,
            client: reqwest::Client::new(),
        }
    }

    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.answer(self.client.get(format!("{}{path}", self.service)))
            .await
    }

    pub async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.answer(
            self.client
                .post(format!("{}{path}", self.service))
                .json(&body),
        )
        .await
    }

    pub async fn management(&self, path: &str) -> (StatusCode, Value) {
        self.answer(self.client.get(format!("{}{path}", self.management)))
            .await
    }

    async fn answer(&self, request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    pub async fn place(&self, items: Value) -> Value {
        let (status, placed) = self.post("/api/orders", json!({"items": items})).await;
        assert_eq!(status, StatusCode::OK, "{placed}");
        placed
    }

    pub async fn confirm(&self, order_id: &str, session_id: &str) -> (StatusCode, Value) {
        self.post(
            &format!("/api/orders/{order_id}/confirm"),
            json!({"sessionId": session_id}),
        )
        .await
    }

    pub async fn status_of(&self, order_id: &str) -> Value {
        let (_, orders) = self.get("/api/orders").await;
        orders
            .as_array()
            .unwrap()
            .iter()
            .find(|order| order["orderId"] == order_id)
            .unwrap_or_else(|| panic!("the shop holds no order {order_id}"))["status"]
            .clone()
    }
}

pub fn order_id(placed: &Value) -> &str {
    placed["order"]["orderId"].as_str().unwrap()
}

#[derive(Clone, Default)]
pub struct Captured(Arc<Mutex<Vec<u8>>>);

impl Captured {
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

thread_local! {
    static CAPTURING: RefCell<Option<Captured>> = const { RefCell::new(None) };
}

static ONE_SUBSCRIBER: Once = Once::new();

struct WriterOfThisThread;

impl Write for WriterOfThisThread {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        CAPTURING.with(|capturing| {
            if let Some(output) = capturing.borrow().as_ref() {
                output.0.lock().unwrap().extend_from_slice(bytes);
            }
            Ok(bytes.len())
        })
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub async fn logged<F: Future>(work: F) -> (F::Output, Captured) {
    ONE_SUBSCRIBER.call_once(|| {
        tracing::subscriber::set_global_default(
            tracing_subscriber::fmt()
                .with_writer(|| WriterOfThisThread)
                .finish(),
        )
        .unwrap();
    });
    let output = Captured::default();
    CAPTURING.with(|capturing| capturing.replace(Some(output.clone())));
    let result = work.await;
    CAPTURING.with(|capturing| capturing.take());
    (result, output)
}
