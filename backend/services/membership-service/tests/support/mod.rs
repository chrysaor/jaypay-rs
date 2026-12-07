#![allow(dead_code)]

use sqlx::migrate::Migrator;
use std::{
    cell::RefCell,
    io::Write,
    net::SocketAddr,
    ops::RangeInclusive,
    sync::{Arc, Mutex, Once},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{OriginalUri, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, get},
};
use jaypay_common::{database::Database, http_client::Url, metrics::Metrics, server::App};
use membership_service::{
    AccountSettings, Memberships, VaultSettings, adapter::persistence::migrations,
};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::{net::TcpListener, time::sleep};
use uuid::Uuid;

const ATTEMPT: Duration = Duration::from_secs(2);
pub const POSTGRES: &str = "postgres";
pub const POSTGRES_TAG: &str =
    "18.4-alpine3.24@sha256:9a8afca54e7861fd90fab5fdf4c42477a6b1cb7d293595148e674e0a3181de15";
const SERVER_LISTENS: &str = "listening on IPv4 address";
pub const TEST_TIMEOUT: Duration = Duration::from_secs(1);
pub const TEST_PORTS: RangeInclusive<u16> = 61000..=65535;

pub const DROPS_WHAT_JAVA_READS: i64 = 2;

pub struct Postgres {
    pub container: ContainerAsync<GenericImage>,
    pub url: String,
    pub beside_java: bool,
}

impl Postgres {
    pub async fn start() -> Self {
        Self::start_in(None).await
    }

    pub async fn start_in(network: Option<(&str, &str)>) -> Self {
        let mut request = GenericImage::new(POSTGRES, POSTGRES_TAG)
            .with_wait_for(WaitFor::message_on_stderr(SERVER_LISTENS))
            .with_mapped_port(free_port(), 5432.tcp())
            .with_env_var("POSTGRES_HOST_AUTH_METHOD", "trust")
            .with_env_var("POSTGRES_USER", "jaypay")
            .with_env_var("POSTGRES_DB", "membership")
            .with_startup_timeout(Duration::from_secs(120));
        if let Some((network, name)) = network {
            request = request.with_network(network).with_container_name(name);
        }
        let container = request.start().await.unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        let url = format!("postgres://jaypay@127.0.0.1:{port}/membership");
        answers(&url).await;
        Self {
            container,
            url,
            beside_java: false,
        }
    }

    pub async fn database(&self) -> Database {
        Database::connect(&self.url, None, &Metrics::default())
            .await
            .unwrap()
    }

    pub fn beside_java(mut self) -> Self {
        self.beside_java = true;
        self
    }

    pub fn migrations(&self) -> Migrator {
        let mut all = migrations();
        if self.beside_java {
            all.migrations = all
                .migrations
                .iter()
                .filter(|migration| migration.version != DROPS_WHAT_JAVA_READS)
                .cloned()
                .collect();
        }
        all
    }
}

async fn answers(url: &str) {
    let mut last = None;
    for _ in 0..120 {
        match tokio::time::timeout(ATTEMPT, PgConnection::connect(url))
            .await
            .unwrap_or_else(|_| Err(sqlx::Error::Io(std::io::ErrorKind::TimedOut.into())))
        {
            Ok(connection) => {
                connection.close().await.unwrap();
                return;
            }
            Err(failure) => last = Some(failure),
        }
        sleep(Duration::from_millis(250)).await;
    }
    panic!("PostgreSQL at {url} did not answer: {last:?}");
}

pub async fn listener() -> TcpListener {
    for _ in 0..1000 {
        let offset =
            Uuid::new_v4().as_u128() % u128::from(TEST_PORTS.end() - TEST_PORTS.start() + 1);
        let port = TEST_PORTS.start() + u16::try_from(offset).unwrap();
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
            return listener;
        }
    }
    panic!("no free port in {TEST_PORTS:?}");
}

pub async fn serve(router: Router) -> SocketAddr {
    let listener = listener().await;
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

pub fn url(address: SocketAddr) -> Url {
    Url::parse(&format!("http://{address}")).unwrap()
}

pub fn generated(length: usize) -> String {
    let mut text = String::new();
    while text.len() < length {
        text.push_str(&Uuid::new_v4().simple().to_string());
    }
    text.truncate(length);
    text
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub body: String,
    pub delay: Duration,
}

impl Reply {
    pub fn with(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            delay: Duration::ZERO,
        }
    }

    pub fn late(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

#[derive(Clone, Debug)]
pub struct Call {
    pub method: Method,
    pub path: String,
    pub query: Option<String>,
    pub headers: HeaderMap,
    pub body: String,
    pub members_stored: Option<i64>,
}

impl Call {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .map(|value| value.to_str().unwrap())
            .unwrap_or_default()
    }
}

pub struct Script {
    pub token: Reply,
    pub create: Reply,
    pub lookup: Reply,
    pub change: Reply,
    pub calls: Vec<Call>,
    pub members: Option<PgPool>,
}

#[derive(Clone)]
pub struct Keycloak {
    pub access: String,
    pub script: Arc<Mutex<Script>>,
}

impl Keycloak {
    pub fn new() -> Self {
        let access = generated(24);
        let script = Script {
            token: Reply::with(200, json!({ "access_token": access }).to_string()),
            create: Reply::with(201, ""),
            lookup: Reply::with(200, "[]"),
            change: Reply::with(204, ""),
            calls: Vec::new(),
            members: None,
        };
        Self {
            access,
            script: Arc::new(Mutex::new(script)),
        }
    }

    pub async fn start(&self) -> Url {
        url(serve(
            Router::new()
                .fallback(any(keycloak))
                .with_state(self.clone()),
        )
        .await)
    }

    pub fn answer(&self, change: impl FnOnce(&mut Script)) {
        change(&mut self.script.lock().unwrap());
    }

    pub fn calls(&self) -> Vec<Call> {
        self.script.lock().unwrap().calls.clone()
    }

    pub fn calls_to(&self, method: Method, path_end: &str) -> Vec<Call> {
        self.calls()
            .into_iter()
            .filter(|call| call.method == method && call.path.ends_with(path_end))
            .collect()
    }

    pub fn has_account(membership_id: &str, email: &str) -> String {
        json!([{
            "id": format!("user-{membership_id}"),
            "username": email,
            "email": email,
            "firstName": "kept",
            "enabled": true,
            "attributes": { "membership_id": [membership_id], "locale": ["ko"] },
        }])
        .to_string()
    }
}

async fn keycloak(
    State(keycloak): State<Keycloak>,
    method: Method,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_owned();
    let (reply, members) = {
        let script = keycloak.script.lock().unwrap();
        let reply = if path.ends_with("/protocol/openid-connect/token") {
            script.token.clone()
        } else if method == Method::POST {
            script.create.clone()
        } else if method == Method::GET {
            script.lookup.clone()
        } else {
            script.change.clone()
        };
        (reply, script.members.clone())
    };
    let members_stored = match members {
        Some(pool) => Some(
            sqlx::query_scalar("SELECT count(*) FROM membership")
                .fetch_one(&pool)
                .await
                .unwrap(),
        ),
        None => None,
    };
    keycloak.script.lock().unwrap().calls.push(Call {
        method,
        path,
        query: uri.query().map(str::to_owned),
        headers,
        body: String::from_utf8(body.to_vec()).unwrap(),
        members_stored,
    });
    sleep(reply.delay).await;
    (
        StatusCode::from_u16(reply.status).unwrap(),
        [("content-type", "application/json")],
        reply.body,
    )
        .into_response()
}

#[derive(Clone)]
pub struct Vault {
    pub token: String,
    pub key: String,
}

impl Vault {
    pub fn holding(key: String) -> Self {
        Self {
            token: generated(26),
            key,
        }
    }

    pub async fn start(&self) -> Url {
        url(serve(
            Router::new()
                .route("/v1/kv-v1/data/encrypt/data/dbkey", get(vault))
                .with_state(self.clone()),
        )
        .await)
    }

    pub fn settings(&self, addr: Url) -> VaultSettings {
        VaultSettings {
            addr,
            token: self.token.clone(),
        }
    }
}

async fn vault(State(vault): State<Vault>, headers: HeaderMap) -> Response {
    if headers.get("x-vault-token").map(|value| value.as_bytes()) != Some(vault.token.as_bytes()) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "errors": ["permission denied"] })),
        )
            .into_response();
    }
    Json(json!({
        "data": {
            "data": { "key": vault.key },
            "metadata": { "version": 1 },
        },
    }))
    .into_response()
}

pub struct Membership {
    pub service: String,
    pub management: String,
    pub database: Database,
    pub keycloak: Keycloak,
    pub vault: Vault,
    pub postgres: Postgres,
    pub memberships: Arc<Memberships>,
    client: reqwest::Client,
}

impl Membership {
    pub async fn start() -> Self {
        Self::start_on(Postgres::start().await).await
    }

    pub async fn start_on(postgres: Postgres) -> Self {
        let keycloak = Keycloak::new();
        let accounts = keycloak.start().await;
        Self::start_with(postgres, keycloak, accounts).await
    }

    pub async fn start_with(postgres: Postgres, keycloak: Keycloak, accounts: Url) -> Self {
        let vault = Vault::holding(generated(32));
        let vault_addr = vault.start().await;
        Self::start_sharing(postgres, keycloak, accounts, vault, vault_addr).await
    }

    pub async fn start_sharing(
        postgres: Postgres,
        keycloak: Keycloak,
        accounts: Url,
        vault: Vault,
        vault_addr: Url,
    ) -> Self {
        let metrics = Metrics::default();
        let database = Database::connect(&postgres.url, None, &metrics)
            .await
            .unwrap();
        database.migrate(postgres.migrations()).await.unwrap();
        keycloak.answer(|script| script.members = Some(database.pool().clone()));
        let memberships: Arc<Memberships> = Arc::new(
            membership_service::memberships(
                database.clone(),
                account_settings(accounts),
                vault.settings(vault_addr),
                metrics.clone(),
                TEST_TIMEOUT,
            )
            .await
            .unwrap(),
        );
        let app = App::with_database(
            membership_service::router(memberships.clone()),
            metrics,
            database.clone(),
        );
        Self {
            service: format!("http://{}", serve(app.service).await),
            management: format!("http://{}", serve(app.management).await),
            database,
            keycloak,
            vault,
            postgres,
            memberships,
            client: named_client(),
        }
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    pub async fn send(&self, request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.send(self.client.get(format!("{}{path}", self.service)))
            .await
    }

    pub async fn get_as(&self, path: &str, member: &str) -> (StatusCode, Value) {
        self.send(
            self.client
                .get(format!("{}{path}", self.service))
                .header("x-jaypay-customer-site", "true")
                .header("x-jaypay-member-id", member),
        )
        .await
    }

    pub async fn post_json(&self, path: &str, body: &str) -> (StatusCode, Value) {
        self.send(
            self.client
                .post(format!("{}{path}", self.service))
                .header("content-type", "application/json")
                .body(body.to_owned()),
        )
        .await
    }

    pub async fn post_json_from_the_site(&self, path: &str, body: &str) -> (StatusCode, Value) {
        self.send(
            self.client
                .post(format!("{}{path}", self.service))
                .header("content-type", "application/json")
                .header("x-jaypay-customer-site", "true")
                .body(body.to_owned()),
        )
        .await
    }

    pub async fn put_json(&self, path: &str, body: &str) -> (StatusCode, Value) {
        self.send(
            self.client
                .put(format!("{}{path}", self.service))
                .header("content-type", "application/json")
                .body(body.to_owned()),
        )
        .await
    }

    pub async fn put_as_staff(&self, path: &str, body: &str) -> (StatusCode, Value) {
        self.send(
            self.client
                .put(format!("{}{path}", self.service))
                .header("content-type", "application/json")
                .header("x-jaypay-staff", STAFF)
                .body(body.to_owned()),
        )
        .await
    }

    pub async fn get_as_staff(&self, path: &str) -> (StatusCode, Value) {
        self.send(
            self.client
                .get(format!("{}{path}", self.service))
                .header("x-jaypay-staff", STAFF),
        )
        .await
    }

    pub async fn post_as_staff(&self, path: &str, body: &str) -> (StatusCode, Value) {
        self.send(
            self.client
                .post(format!("{}{path}", self.service))
                .header("content-type", "application/json")
                .header("x-jaypay-staff", STAFF)
                .body(body.to_owned()),
        )
        .await
    }

    pub async fn account_state(&self, membership_id: i64) -> Option<String> {
        sqlx::query_scalar("SELECT account_state FROM membership WHERE membership_id = $1")
            .bind(membership_id)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn sign_up(&self, name: &str, email: &str, address: &str, corp: bool) -> Value {
        let (status, answer) = self
            .post_json("/memberships", &sign_up(name, email, address, corp))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    pub async fn stored(&self, membership_id: i64) -> Option<Stored> {
        sqlx::query_as::<_, Stored>(
            "SELECT name, email, address, is_valid, is_corp, refresh_token FROM membership WHERE membership_id = $1",
        )
        .bind(membership_id)
        .fetch_optional(self.database.pool())
        .await
        .unwrap()
    }

    pub async fn count(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM membership")
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn insert(
        &self,
        id: i64,
        name: Option<&str>,
        address: &str,
        valid: bool,
        corp: bool,
    ) {
        sqlx::query(
            "INSERT INTO membership (membership_id, name, email, address, is_valid, is_corp, refresh_token) VALUES ($1, $2, NULL, $3, $4, $5, '')",
        )
        .bind(id)
        .bind(name)
        .bind(address)
        .bind(valid)
        .bind(corp)
        .execute(self.database.pool())
        .await
        .unwrap();
    }
}

pub fn account_settings(url: Url) -> AccountSettings {
    AccountSettings {
        url,
        realm: "customer".to_owned(),
        client_id: "jaypay-membership-service".to_owned(),
        client_secret: generated(20),
    }
}

#[derive(Debug, sqlx::FromRow)]
pub struct Stored {
    pub name: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    pub is_valid: bool,
    pub is_corp: bool,
    pub refresh_token: Option<String>,
}

pub fn password() -> String {
    format!("Pw-{}", generated(12))
}

pub fn sign_up(name: &str, email: &str, address: &str, corp: bool) -> String {
    json!({
        "name": name,
        "email": email,
        "password": password(),
        "address": address,
        "corp": corp,
    })
    .to_string()
}

pub fn edit(membership_id: &str, name: &str, email: &str, address: &str) -> String {
    json!({
        "membershipId": membership_id,
        "name": name,
        "email": email,
        "address": address,
        "valid": true,
        "corp": false,
        "reasonCode": "CUSTOMER_REQUEST",
        "reason": "The member asked for it",
    })
    .to_string()
}

pub const STAFF: &str = "operator-kim";
pub const CALLER: &str = "payment-service";

pub fn named_client() -> reqwest::Client {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "x-jaypay-service",
        reqwest::header::HeaderValue::from_static(CALLER),
    );
    reqwest::Client::builder()
        .default_headers(headers)
        .build()
        .unwrap()
}

pub fn id(answer: &Value) -> i64 {
    answer["membershipId"].as_str().unwrap().parse().unwrap()
}

pub fn assert_default_error(body: &Value, status: u16, error: &str, path: &str) {
    assert_eq!(body["status"], status, "{body}");
    assert_eq!(body["error"], error, "{body}");
    assert_eq!(body["path"], path, "{body}");
    assert!(body["timestamp"].is_string(), "{body}");
    assert_eq!(body.as_object().unwrap().len(), 4, "{body}");
}

pub fn assert_refused(body: &Value, error: &str, message: &str) {
    assert_eq!(body, &json!({ "error": error, "message": message }));
}

#[derive(Clone, Default)]
pub struct Captured(pub Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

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
            if let Some(output) = capturing.borrow_mut().as_mut() {
                output.write_all(bytes)?;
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

pub fn free_port() -> u16 {
    static PICKED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let turn = PICKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let offset = std::process::id().wrapping_mul(7919).wrapping_add(turn) % PORTS;
        let port = FIRST_PORT + u16::try_from(offset).unwrap();
        if ["127.0.0.1", "0.0.0.0"]
            .iter()
            .all(|host| std::net::TcpListener::bind((*host, port)).is_ok())
        {
            return port;
        }
    }
}

const FIRST_PORT: u16 = 20000;
const PORTS: u32 = 12768;
