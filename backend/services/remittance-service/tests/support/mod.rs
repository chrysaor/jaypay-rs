#![allow(dead_code)]

pub mod jaypay;

use sqlx::migrate::Migrator;
use std::{
    net::SocketAddr,
    ops::RangeInclusive,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::Router;
use jaypay_common::{
    approval::Tiers,
    database::Database,
    flow::{FlowEvents, WaitingSteps},
    http_client::Url,
    metrics::Metrics,
    server::App,
};
use remittance_service::{
    AMOUNT_MAX, Neighbours, RemittanceApprovals, Remittances, adapter::persistence::migrations,
    application::SweepPolicy, failpoints::FailPointRegistry,
};
use reqwest::StatusCode;
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::{net::TcpListener, time::sleep};
use uuid::Uuid;

pub use jaypay::JayPay;

const ATTEMPT: Duration = Duration::from_secs(2);
pub const POSTGRES: &str = "postgres";
const SERVER_LISTENS: &str = "listening on IPv4 address";
pub const POSTGRES_TAG: &str =
    "18.7-alpine3.24@sha256:0115267ab5a509022df9319c77be365cef335adb71556c75f60f5360ee247e71";
pub const CONCURRENT_REQUESTS: usize = 16;
pub const TEST_SWEEP: SweepPolicy = SweepPolicy {
    retry_after: Duration::ZERO,
    attempts: 3,
    bank_processing_review_after: Duration::from_secs(3600),
};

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
            .with_env_var("POSTGRES_DB", "remittance")
            .with_startup_timeout(Duration::from_secs(120));
        if let Some((network, name)) = network {
            request = request.with_network(network).with_container_name(name);
        }
        let container = request.start().await.unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        let url = format!("postgres://jaypay@127.0.0.1:{port}/remittance");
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

pub const TEST_PORTS: RangeInclusive<u16> = 61000..=65535;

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

pub struct Remittance {
    pub service: String,
    pub management: String,
    pub remittances: Arc<Remittances>,
    pub database: Database,
    pub jaypay: JayPay,
    pub others: String,
    pub postgres: Postgres,
    pub failpoints: Arc<FailPointRegistry>,
    pub approvals: Arc<RemittanceApprovals>,
    client: reqwest::Client,
    steps: Mutex<(WaitingSteps, Vec<Value>)>,
}

impl Remittance {
    pub async fn start() -> Self {
        Self::start_with(TEST_SWEEP).await
    }

    pub async fn start_with(sweep: SweepPolicy) -> Self {
        let postgres = Postgres::start().await;
        Self::start_on(postgres, sweep).await
    }

    pub async fn start_on(postgres: Postgres, sweep: SweepPolicy) -> Self {
        let jaypay = JayPay::default();
        let url = jaypay.start().await;
        Self::start_beside(postgres, sweep, jaypay, url).await
    }

    pub async fn start_beside(
        postgres: Postgres,
        sweep: SweepPolicy,
        jaypay: JayPay,
        url: Url,
    ) -> Self {
        let metrics = Metrics::default();
        let database = Database::connect(&postgres.url, None, &metrics)
            .await
            .unwrap();
        database.migrate(postgres.migrations()).await.unwrap();
        let (flow, steps) = FlowEvents::waiting_on(&metrics);
        let failpoints = Arc::<FailPointRegistry>::default();
        let others = url.to_string().trim_end_matches('/').to_owned();
        let neighbours = Neighbours {
            membership: url.clone(),
            banking: url.clone(),
            money: url,
        };
        let remittances = Arc::new(
            remittance_service::remittances(
                database.clone(),
                neighbours,
                flow,
                metrics.clone(),
                sweep,
            )
            .unwrap()
            .with_failpoints(failpoints.clone()),
        );
        let approvals = remittance_service::approvals(
            remittances.clone(),
            database.pool().clone(),
            &metrics,
            Duration::from_secs(7 * 24 * 60 * 60),
        );
        let gate = remittance_service::staff_gate(
            approvals.clone(),
            owner_tiers(),
            Url::parse(&others).unwrap(),
            &metrics,
        )
        .unwrap();
        let app = App::with_database(
            remittance_service::router(remittances.clone(), AMOUNT_MAX, approvals.clone(), gate),
            metrics,
            database.clone(),
        );
        Self {
            service: format!("http://{}", serve(app.service).await),
            management: format!("http://{}", serve(app.management).await),
            remittances,
            database,
            jaypay,
            others,
            postgres,
            failpoints,
            approvals,
            client: reqwest::Client::new(),
            steps: Mutex::new((steps, Vec::new())),
        }
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    pub async fn metrics(&self) -> String {
        self.client
            .get(format!("{}/metrics", self.management))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
    }

    pub async fn post(&self, body: &str) -> (StatusCode, Value) {
        self.send(
            self.client
                .post(format!("{}/remittance/request", self.service))
                .header("content-type", "application/json")
                .body(body.to_owned()),
        )
        .await
    }

    pub async fn remit(&self, body: &str) -> Value {
        let (status, answer) = self.post(body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    pub async fn history(&self, membership_id: &str) -> Value {
        let (status, answer) = self
            .send(
                self.client
                    .get(format!("{}/remittance/{membership_id}", self.service)),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    pub async fn send(&self, request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let mut copy = request.try_clone();
        let mut answer = self.send_once(request).await;
        for _ in 0..SENT_AGAIN_WHILE_BUSY {
            if !told_to_send_again(&answer) {
                break;
            }
            let Some(request) = copy else { break };
            copy = request.try_clone();
            answer = self.send_once(request).await;
        }
        answer
    }

    pub async fn send_once(&self, request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    pub async fn sweep(&self) {
        self.requested("- interval '1 second'").await;
        self.remittances.sweep().await.unwrap();
    }

    pub async fn clock_steps_back(&self) {
        self.requested("+ interval '500 milliseconds'").await;
    }

    async fn requested(&self, shift: &'static str) {
        let mut waiting = self.database.begin().await.unwrap();
        sqlx::query("SET LOCAL lock_timeout = 0")
            .execute(&mut *waiting)
            .await
            .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE remittance SET requested_at = requested_at {shift}"
        )))
        .execute(&mut *waiting)
        .await
        .unwrap();
        waiting.commit().await.unwrap();
    }

    pub async fn stored_status(&self, request_id: &str) -> String {
        self.stored(
            "SELECT remittance_status FROM remittance WHERE request_id = $1",
            request_id,
        )
        .await
    }

    pub async fn stored_remittance_id(&self, request_id: &str) -> String {
        self.stored(
            "SELECT remittance_id::text FROM remittance WHERE request_id = $1",
            request_id,
        )
        .await
    }

    pub async fn stored_bank(&self, request_id: &str) -> StoredBank {
        let (answer, refusal_code, refusal_message, mismatch, answered, processing) =
            sqlx::query_as(
                "SELECT bank_answer, bank_refusal_code, bank_refusal_message, bank_answer_mismatch, \
                        bank_answered_at IS NOT NULL, bank_processing_since IS NOT NULL \
                 FROM remittance WHERE request_id = $1",
            )
            .bind(request_id)
            .fetch_one(self.database.pool())
            .await
            .unwrap();
        StoredBank {
            answer,
            refusal_code,
            refusal_message,
            mismatch,
            answered,
            processing,
        }
    }

    async fn stored(&self, sql: &'static str, request_id: &str) -> String {
        sqlx::query_scalar(sql)
            .bind(request_id)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    pub fn flow_steps(&self, request_id: &str) -> Vec<Value> {
        let mut steps = self.steps.lock().unwrap();
        let (waiting, seen) = &mut *steps;
        while let Ok((step, _)) = waiting.try_recv() {
            seen.push(serde_json::to_value(step).unwrap());
        }
        seen.iter()
            .filter(|step| step["flowId"] == request_id)
            .cloned()
            .collect()
    }

    pub fn takes_flow_steps(&self) -> Vec<Value> {
        let mut steps = self.steps.lock().unwrap();
        let (waiting, seen) = &mut *steps;
        while let Ok((step, _)) = waiting.try_recv() {
            seen.push(serde_json::to_value(step).unwrap());
        }
        std::mem::take(seen)
    }

    pub fn steps_and_outcomes(&self, request_id: &str) -> Vec<String> {
        self.flow_steps(request_id)
            .iter()
            .map(|step| {
                format!(
                    "{} {}",
                    step["step"].as_str().unwrap(),
                    step["outcome"].as_str().unwrap()
                )
            })
            .collect()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct StoredBank {
    pub answer: Option<String>,
    pub refusal_code: Option<String>,
    pub refusal_message: Option<String>,
    pub mismatch: bool,
    pub answered: bool,
    pub processing: bool,
}

pub fn owner_tiers() -> Tiers {
    Tiers::new(100_000, 1_000_000, 1_000_000).unwrap()
}

pub fn request_id() -> String {
    Uuid::new_v4().to_string()
}

pub fn to_member(request_id: &str, sender: &str, receiver: &str, amount: &str) -> String {
    format!(
        r#"{{"requestId":"{request_id}","fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":0,"amount":{amount}}}"#
    )
}

pub fn to_bank(request_id: &str, sender: &str, bank: &str, account: &str, amount: &str) -> String {
    format!(
        r#"{{"requestId":"{request_id}","fromMembershipId":"{sender}","toBankName":"{bank}","toBankAccountNumber":"{account}","remittanceType":1,"amount":{amount}}}"#
    )
}

pub fn error(answer: &Value) -> &str {
    answer["error"].as_str().unwrap_or_default()
}

pub fn status(answer: &Value) -> &str {
    answer["remittanceStatus"].as_str().unwrap()
}

pub fn id(answer: &Value) -> &str {
    answer["remittanceId"].as_str().unwrap()
}

pub fn assert_default_error(body: &Value, status: u16, error: &str, path: &str) {
    assert_eq!(body["status"], status, "{body}");
    assert_eq!(body["error"], error, "{body}");
    assert_eq!(body["path"], path, "{body}");
    assert!(body["timestamp"].is_string(), "{body}");
    assert_eq!(body.as_object().unwrap().len(), 4, "{body}");
}

pub fn url(address: SocketAddr) -> Url {
    Url::parse(&format!("http://{address}")).unwrap()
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

const SENT_AGAIN_WHILE_BUSY: usize = 200;

fn told_to_send_again(answer: &(StatusCode, Value)) -> bool {
    answer.0 == StatusCode::SERVICE_UNAVAILABLE && answer.1["error"] == "RECORD_BUSY"
}
