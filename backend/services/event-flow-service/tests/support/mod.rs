#![allow(dead_code)]

#[path = "../../../../libs/common/tests/support/group.rs"]
pub mod group;

use jaypay_common::instant::text;
use sqlx::migrate::Migrator;
use std::{net::SocketAddr, ops::RangeInclusive, sync::Arc, time::Duration};
use time::OffsetDateTime;

use axum::Router;
use event_flow_service::{
    Flows, RETENTION, adapter::kafka::FlowStepRecords, adapter::persistence::migrations,
};
use jaypay_common::{
    consumer::{Handler, Refused},
    database::Database,
    metrics::Metrics,
    server::App,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{ContainerPort, IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::{net::TcpListener, time::sleep};
use uuid::Uuid;

const ATTEMPT: Duration = Duration::from_secs(2);
const POSTGRES: &str = "postgres";
const POSTGRES_TAG: &str =
    "18.7-alpine3.24@sha256:0115267ab5a509022df9319c77be365cef335adb71556c75f60f5360ee247e71";
const KAFKA: &str = "apache/kafka";
const KAFKA_TAG: &str =
    "4.4.0@sha256:833b867a9585a141da455dc2b57431c65cbccb27f11c91f694444cca9f777e0f";
pub const TOPIC: &str = "jaypay.flow.events";

pub const DROPS_WHAT_JAVA_READS: i64 = 3;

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
            .with_wait_for(WaitFor::message_on_stderr("listening on IPv4 address"))
            .with_mapped_port(free_port(), 5432.tcp())
            .with_env_var("POSTGRES_HOST_AUTH_METHOD", "trust")
            .with_env_var("POSTGRES_USER", "jaypay")
            .with_env_var("POSTGRES_DB", "event_flow")
            .with_startup_timeout(Duration::from_secs(120));
        if let Some((network, name)) = network {
            request = request.with_network(network).with_container_name(name);
        }
        let container = request.start().await.unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        let url = format!("postgres://jaypay@127.0.0.1:{port}/event_flow");
        let mut last = None;
        for _ in 0..120 {
            match tokio::time::timeout(ATTEMPT, PgConnection::connect(&url))
                .await
                .unwrap_or_else(|_| Err(sqlx::Error::Io(std::io::ErrorKind::TimedOut.into())))
            {
                Ok(connection) => {
                    connection.close().await.unwrap();
                    return Self {
                        container,
                        url,
                        beside_java: false,
                    };
                }
                Err(failure) => last = Some(failure),
            }
            sleep(Duration::from_millis(250)).await;
        }
        panic!("PostgreSQL at {url} did not answer: {last:?}");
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

pub struct Kafka {
    pub container: ContainerAsync<GenericImage>,
    pub from_host: String,
    pub from_network: Option<String>,
}

impl Kafka {
    pub async fn start() -> Self {
        Self::start_in(None).await
    }

    pub async fn start_in(network: Option<(&str, &str)>) -> Self {
        let port = free_port();
        let inside = network.map(|(_, name)| format!("{name}:19092"));
        let mut listeners = String::from("HOST://:9092,CONTROLLER://:9093");
        let mut advertised = format!("HOST://127.0.0.1:{port}");
        if let Some(inside) = &inside {
            listeners.push_str(",INSIDE://:19092");
            advertised.push_str(&format!(",INSIDE://{inside}"));
        }
        let mut request = GenericImage::new(KAFKA, KAFKA_TAG)
            .with_wait_for(WaitFor::message_on_stdout("Kafka Server started"))
            .with_mapped_port(port, ContainerPort::Tcp(9092))
            .with_env_var("KAFKA_NODE_ID", "1")
            .with_env_var("KAFKA_PROCESS_ROLES", "broker,controller")
            .with_env_var("KAFKA_LISTENERS", listeners)
            .with_env_var("KAFKA_ADVERTISED_LISTENERS", advertised)
            .with_env_var(
                "KAFKA_LISTENER_SECURITY_PROTOCOL_MAP",
                "CONTROLLER:PLAINTEXT,HOST:PLAINTEXT,INSIDE:PLAINTEXT",
            )
            .with_env_var("KAFKA_INTER_BROKER_LISTENER_NAME", "HOST")
            .with_env_var("KAFKA_CONTROLLER_LISTENER_NAMES", "CONTROLLER")
            .with_env_var("KAFKA_CONTROLLER_QUORUM_VOTERS", "1@localhost:9093")
            .with_env_var("KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR", "1")
            .with_env_var("KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS", "0")
            .with_env_var("KAFKA_NUM_PARTITIONS", "3")
            .with_env_var("KAFKA_HEAP_OPTS", "-Xms256m -Xmx256m")
            .with_startup_timeout(Duration::from_secs(120));
        if let Some((network, name)) = network {
            request = request.with_network(network).with_container_name(name);
        }
        let container = request.start().await.unwrap();
        Self {
            container,
            from_host: format!("127.0.0.1:{port}"),
            from_network: inside,
        }
    }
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

pub struct EventFlow {
    pub service: String,
    pub management: String,
    pub flows: Arc<Flows>,
    pub database: Database,
    pub postgres: Postgres,
    records: FlowStepRecords<Flows>,
    client: reqwest::Client,
}

impl EventFlow {
    pub async fn start() -> Self {
        Self::start_on(Postgres::start().await).await
    }

    pub async fn start_on(postgres: Postgres) -> Self {
        let metrics = Metrics::default();
        let database = Database::connect(&postgres.url, None, &metrics)
            .await
            .unwrap();
        database.migrate(postgres.migrations()).await.unwrap();
        let flows = Arc::new(event_flow_service::flows(database.clone(), RETENTION));
        let app = App::with_database(
            event_flow_service::router(flows.clone(), database.clone()),
            metrics,
            database.clone(),
        );
        Self {
            service: format!("http://{}", serve(app.service).await),
            management: format!("http://{}", serve(app.management).await),
            records: FlowStepRecords::new(flows.clone()),
            flows,
            database,
            postgres,
            client: reqwest::Client::new(),
        }
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    pub async fn deliver(&self, record: &str) -> Result<(), Refused> {
        self.records.handle(Some(record.as_bytes())).await
    }

    pub async fn refuses_for_good(&self, record: &str) -> bool {
        matches!(self.deliver(record).await, Err(Refused::Never(_)))
    }

    pub async fn send(&self, record: &str) {
        self.deliver(record).await.unwrap();
    }

    pub async fn text(&self, path: &str) -> (StatusCode, String) {
        let response = self
            .client
            .get(format!("{}{path}", self.service))
            .send()
            .await
            .unwrap();
        (response.status(), response.text().await.unwrap())
    }

    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        let (status, text) = self.text(path).await;
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    pub async fn flow(&self, flow_type: &str, flow_id: &str) -> Value {
        let (status, body) = self.get(&format!("/flows/{flow_type}/{flow_id}")).await;
        assert_eq!(status, StatusCode::OK, "{flow_type}/{flow_id}: {body}");
        body
    }

    pub async fn flow_ids(&self, path: &str) -> Vec<String> {
        let (status, body) = self.get(path).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        flow_ids(&body)
    }

    pub async fn rows(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }
}

pub fn flow_id() -> String {
    Uuid::new_v4().to_string()
}

pub fn step(
    flow_type: &str,
    flow_id: &str,
    step: &str,
    service: &str,
    outcome: &str,
    reason: Option<&str>,
    at: OffsetDateTime,
) -> String {
    json!({
        "flowType": flow_type,
        "flowId": flow_id,
        "step": step,
        "service": service,
        "outcome": outcome,
        "reason": reason,
        "occurredAt": instant(at),
        "membershipId": "12",
        "amount": 3000,
    })
    .to_string()
}

pub fn instant(at: OffsetDateTime) -> String {
    text(at)
}

pub fn steps(flow: &Value) -> Vec<String> {
    flow["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["step"].as_str().unwrap().to_owned())
        .collect()
}

pub fn flow_ids(body: &Value) -> Vec<String> {
    body.as_array()
        .unwrap()
        .iter()
        .map(|flow| flow["flowId"].as_str().unwrap().to_owned())
        .collect()
}

pub fn in_order(all: &[String], first: &str, then: &str) -> bool {
    let first = all.iter().position(|id| id == first);
    let then = all.iter().position(|id| id == then);
    matches!((first, then), (Some(first), Some(then)) if first < then)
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
