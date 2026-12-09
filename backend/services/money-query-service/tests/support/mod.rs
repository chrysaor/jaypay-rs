#![allow(dead_code)]

#[path = "../../../../libs/common/tests/support/group.rs"]
pub mod group;

use jaypay_common::instant::text_in_millis;
use sqlx::migrate::Migrator;
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    ops::RangeInclusive,
    sync::{Arc, Mutex},
    time::Duration,
};
use time::OffsetDateTime;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{
    consumer::{Handler, Refused},
    database::Database,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
};
use money_query_service::{
    Totals, adapter::kafka::WalletRechargedRecords, adapter::persistence::migrations,
    application::Patience,
};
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
pub const TEST_PORTS: RangeInclusive<u16> = 61000..=65535;
pub const QUICK: Patience = Patience {
    give_up_after: Duration::from_secs(1),
    ask_again_after: Duration::from_millis(50),
};

pub const DROPS_WHAT_JAVA_READS: i64 = 5;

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
            .with_env_var("POSTGRES_DB", "money_query")
            .with_startup_timeout(Duration::from_secs(120));
        if let Some((network, name)) = network {
            request = request.with_network(network).with_container_name(name);
        }
        let container = request.start().await.unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        let url = format!("postgres://jaypay@127.0.0.1:{port}/money_query");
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
    pub broker: String,
}

impl Kafka {
    pub async fn start() -> Self {
        let port = free_port();
        let container = GenericImage::new(KAFKA, KAFKA_TAG)
            .with_wait_for(WaitFor::message_on_stdout("Kafka Server started"))
            .with_mapped_port(port, ContainerPort::Tcp(9092))
            .with_env_var("KAFKA_NODE_ID", "1")
            .with_env_var("KAFKA_PROCESS_ROLES", "broker,controller")
            .with_env_var("KAFKA_LISTENERS", "PLAINTEXT://:9092,CONTROLLER://:9093")
            .with_env_var(
                "KAFKA_ADVERTISED_LISTENERS",
                format!("PLAINTEXT://127.0.0.1:{port}"),
            )
            .with_env_var(
                "KAFKA_LISTENER_SECURITY_PROTOCOL_MAP",
                "CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT",
            )
            .with_env_var("KAFKA_CONTROLLER_LISTENER_NAMES", "CONTROLLER")
            .with_env_var("KAFKA_CONTROLLER_QUORUM_VOTERS", "1@localhost:9093")
            .with_env_var("KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR", "1")
            .with_env_var("KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS", "0")
            .with_env_var("KAFKA_NUM_PARTITIONS", "3")
            .with_env_var("KAFKA_HEAP_OPTS", "-Xms256m -Xmx256m")
            .with_startup_timeout(Duration::from_secs(120))
            .start()
            .await
            .unwrap();
        Self {
            container,
            broker: format!("127.0.0.1:{port}"),
        }
    }
}

impl Kafka {
    pub async fn topic(&self, topic: &str, partitions: i32) {
        rskafka::client::ClientBuilder::new(vec![self.broker.clone()])
            .build()
            .await
            .unwrap()
            .controller_client()
            .unwrap()
            .create_topic(topic, partitions, 1, 5_000)
            .await
            .unwrap();
    }

    pub async fn produce(&self, topic: &str, partition: i32, value: &str) {
        rskafka::client::ClientBuilder::new(vec![self.broker.clone()])
            .build()
            .await
            .unwrap()
            .partition_client(
                topic,
                partition,
                rskafka::client::partition::UnknownTopicHandling::Retry,
            )
            .await
            .unwrap()
            .produce(
                vec![rskafka::record::Record {
                    key: None,
                    value: Some(value.as_bytes().to_vec()),
                    headers: Default::default(),
                    timestamp: jaypay_common::producer::timestamp(OffsetDateTime::now_utc()),
                }],
                rskafka::client::partition::Compression::NoCompression,
            )
            .await
            .unwrap();
    }
}

#[derive(Default)]
struct Answers {
    unknown: HashSet<String>,
    without_address: HashSet<String>,
    failing: HashMap<String, usize>,
    asked: HashMap<String, usize>,
}

#[derive(Clone, Default)]
pub struct Membership(Arc<Mutex<Answers>>);

impl Membership {
    pub fn unknown(&self, member: &str) {
        self.0.lock().unwrap().unknown.insert(member.to_owned());
    }

    pub fn without_address(&self, member: &str) {
        self.0
            .lock()
            .unwrap()
            .without_address
            .insert(member.to_owned());
    }

    pub fn known(&self, member: &str) {
        let mut answers = self.0.lock().unwrap();
        answers.unknown.remove(member);
        answers.without_address.remove(member);
        answers.failing.remove(member);
    }

    pub fn failing(&self, member: &str, times: usize) {
        self.0
            .lock()
            .unwrap()
            .failing
            .insert(member.to_owned(), times);
    }

    pub fn asked(&self, member: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .asked
            .get(member)
            .copied()
            .unwrap_or(0)
    }

    pub async fn start(&self) -> Url {
        let router = Router::new()
            .route("/memberships/{membershipId}", get(membership))
            .with_state(self.clone());
        Url::parse(&format!("http://{}", serve(router).await)).unwrap()
    }
}

pub fn address_of(member: &str) -> String {
    format!("Region-{member}")
}

async fn membership(State(membership): State<Membership>, Path(member): Path<String>) -> Response {
    let mut answers = membership.0.lock().unwrap();
    *answers.asked.entry(member.clone()).or_default() += 1;
    if answers.unknown.contains(&member) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(left) = answers.failing.get_mut(&member)
        && *left > 0
    {
        *left -= 1;
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let address = (!answers.without_address.contains(&member)).then(|| address_of(&member));
    Json(json!({
        "membershipId": member,
        "name": "Member",
        "email": "member@example.com",
        "address": address,
        "valid": true,
        "corp": false,
    }))
    .into_response()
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

pub struct MoneyQuery {
    pub service: String,
    pub management: String,
    pub totals: Arc<Totals>,
    pub database: Database,
    pub postgres: Postgres,
    pub membership: Membership,
    membership_url: Url,
    records: WalletRechargedRecords<Totals>,
    client: reqwest::Client,
}

impl MoneyQuery {
    pub async fn start() -> Self {
        Self::start_on(Postgres::start().await).await
    }

    pub async fn start_on(postgres: Postgres) -> Self {
        let membership = Membership::default();
        let membership_url = membership.start().await;
        let url = membership_url.clone();
        let metrics = Metrics::default();
        let database = Database::connect(&postgres.url, None, &metrics)
            .await
            .unwrap();
        database.migrate(postgres.migrations()).await.unwrap();
        let totals = Arc::new(money_query_service::totals(
            database.clone(),
            HttpClient::new("test-caller", metrics.clone(), REQUEST_TIMEOUT).unwrap(),
            url,
            QUICK,
            Duration::ZERO,
        ));
        let app = money_query_service::serving(totals.clone(), metrics, database.clone());
        Self {
            service: format!("http://{}", serve(app.service).await),
            management: format!("http://{}", serve(app.management).await),
            records: WalletRechargedRecords::new(totals.clone()),
            totals,
            database,
            postgres,
            membership,
            membership_url,
            client: reqwest::Client::new(),
        }
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    pub async fn deliver(&self, record: &str) -> Result<(), Refused> {
        self.records.handle(Some(record.as_bytes())).await
    }

    pub async fn deliver_no_value(&self) -> Result<(), Refused> {
        self.records.handle(None).await
    }

    pub async fn instance(&self) -> WalletRechargedRecords<Totals> {
        WalletRechargedRecords::new(self.totals_trying_again_after(Duration::ZERO).await)
    }

    pub async fn totals_trying_again_after(&self, try_again_after: Duration) -> Arc<Totals> {
        let metrics = Metrics::default();
        let database = Database::connect(&self.postgres.url, None, &metrics)
            .await
            .unwrap();
        Arc::new(money_query_service::totals(
            database,
            HttpClient::new("test-caller", metrics, REQUEST_TIMEOUT).unwrap(),
            self.membership_url.clone(),
            QUICK,
            try_again_after,
        ))
    }

    pub async fn close(
        &self,
        message_id: &str,
        staff: Option<&str>,
        body: &Value,
    ) -> (StatusCode, Value) {
        let mut request = self
            .client
            .post(format!(
                "{}/money/query/recharges-waiting-for-address/{message_id}/close",
                self.service
            ))
            .json(body);
        if let Some(staff) = staff {
            request = request.header("x-jaypay-staff", staff);
        }
        let response = request.send().await.unwrap();
        (response.status(), response.json().await.unwrap())
    }

    pub async fn parked(&self) -> Value {
        let (status, body) = self.answer("/money/query/parked-records").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        serde_json::from_str(&body).unwrap()
    }

    pub async fn end_parked(
        &self,
        place: &str,
        action: &str,
        staff: Option<&str>,
        body: &Value,
    ) -> (StatusCode, Value) {
        let mut request = self
            .client
            .post(format!(
                "{}/money/query/parked-records/{place}/{action}",
                self.service
            ))
            .json(body);
        if let Some(staff) = staff {
            request = request.header("x-jaypay-staff", staff);
        }
        let response = request.send().await.unwrap();
        (response.status(), response.json().await.unwrap())
    }

    pub async fn park(&self, offset: i64, value: &str) {
        sqlx::query(
            "INSERT INTO kafka_parked_record (consumer_group, topic, kafka_partition, kafka_offset, record_value, error, tries) \
             VALUES ('money-query-service', 'jaypay.wallet.recharged', 0, $1, $2, 'PostgreSQL refuses a value of the record', 1)",
        )
        .bind(offset)
        .bind(value.as_bytes())
        .execute(self.database.pool())
        .await
        .unwrap();
    }

    pub async fn waiting(&self) -> Value {
        let (status, body) = self
            .answer("/money/query/recharges-waiting-for-address")
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        serde_json::from_str(&body).unwrap()
    }

    pub async fn text(&self, sql: &'static str) -> Option<String> {
        sqlx::query_scalar(sql)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn send(&self, record: &str) {
        self.deliver(record).await.unwrap();
    }

    pub async fn answer(&self, path: &str) -> (StatusCode, String) {
        let response = self
            .client
            .get(format!("{}{path}", self.service))
            .send()
            .await
            .unwrap();
        (response.status(), response.text().await.unwrap())
    }

    pub async fn total_at(&self, address: &str) -> i64 {
        let path = format!("/money/query/get-money-sum-by-address/{address}");
        let (status, body) = self.answer(&path).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        body.parse().unwrap()
    }

    pub async fn total_of(&self, member: &str) -> i64 {
        self.total_at(&address_of(member)).await
    }

    pub async fn daily(&self, member: &str) -> Vec<(String, i64)> {
        sqlx::query_as::<_, (time::Date, i64)>(
            "SELECT day, balance FROM region_daily_total WHERE address = $1 ORDER BY day",
        )
        .bind(address_of(member))
        .fetch_all(self.database.pool())
        .await
        .unwrap()
        .into_iter()
        .map(|(day, balance)| (day.to_string(), balance))
        .collect()
    }

    pub async fn rows(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }
}

pub fn member() -> String {
    Uuid::new_v4().simple().to_string()
}

pub fn recharged(member: &str, amount: i64) -> String {
    recharged_at(member, amount, OffsetDateTime::now_utc())
}

pub fn recharged_at(member: &str, amount: i64, at: OffsetDateTime) -> String {
    with_id(&Uuid::new_v4().to_string(), member, amount, at)
}

pub fn with_id(message_id: &str, member: &str, amount: i64, at: OffsetDateTime) -> String {
    json!({
        "rechargingRequestId": Uuid::new_v4().to_string(),
        "membershipId": member,
        "amount": amount,
        "rechargedAt": text_in_millis(at),
        "messageId": message_id,
    })
    .to_string()
}

pub fn without(record: &str, field: &str) -> String {
    let mut value: Value = serde_json::from_str(record).unwrap();
    value.as_object_mut().unwrap().remove(field);
    value.to_string()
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
