#![allow(dead_code)]

use std::{collections::BTreeMap, time::Duration};

use jaypay_common::{database::Database, metrics::Metrics};
use rskafka::{
    client::{
        Client, ClientBuilder,
        partition::{Compression, UnknownTopicHandling},
    },
    record::Record,
};
use sqlx::{Connection, PgConnection};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{ContainerPort, IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::time::sleep;

const KAFKA: &str = "apache/kafka";
const KAFKA_TAG: &str =
    "4.4.0@sha256:833b867a9585a141da455dc2b57431c65cbccb27f11c91f694444cca9f777e0f";
const ATTEMPT: Duration = Duration::from_secs(2);
const POSTGRES: &str = "postgres";
const POSTGRES_TAG: &str =
    "18.7-alpine3.24@sha256:0115267ab5a509022df9319c77be365cef335adb71556c75f60f5360ee247e71";
pub const OFFSETS_TABLE: &str = "CREATE TABLE kafka_consumer_offset (consumer_group varchar(255) NOT NULL, \
     topic varchar(255) NOT NULL, kafka_partition integer NOT NULL, next_offset bigint NOT NULL, \
     PRIMARY KEY (consumer_group, topic, kafka_partition))";

pub const PARKED_TABLE: &str = include_str!(
    "../../../../services/money-query-service/migrations/0007_kafka_parked_record.sql"
);

pub async fn kafka() -> (ContainerAsync<GenericImage>, String) {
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
    (container, format!("127.0.0.1:{port}"))
}

pub async fn postgres() -> (ContainerAsync<GenericImage>, Database) {
    let container = GenericImage::new(POSTGRES, POSTGRES_TAG)
        .with_wait_for(WaitFor::message_on_stderr("listening on IPv4 address"))
        .with_mapped_port(free_port(), 5432.tcp())
        .with_env_var("POSTGRES_HOST_AUTH_METHOD", "trust")
        .with_env_var("POSTGRES_USER", "jaypay")
        .with_env_var("POSTGRES_DB", "consumer")
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    let url = format!("postgres://jaypay@127.0.0.1:{port}/consumer");
    for _ in 0..120 {
        if let Ok(connection) = tokio::time::timeout(ATTEMPT, PgConnection::connect(&url))
            .await
            .unwrap_or_else(|_| Err(sqlx::Error::Io(std::io::ErrorKind::TimedOut.into())))
        {
            connection.close().await.unwrap();
            break;
        }
        sleep(Duration::from_millis(250)).await;
    }
    let database = Database::connect(&url, None, &Metrics::default())
        .await
        .unwrap();
    sqlx::query(OFFSETS_TABLE)
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::raw_sql(PARKED_TABLE)
        .execute(database.pool())
        .await
        .unwrap();
    (container, database)
}

pub async fn client(broker: &str) -> Client {
    ClientBuilder::new(vec![broker.to_owned()])
        .build()
        .await
        .unwrap()
}

pub async fn create_topic(broker: &str, topic: &str, partitions: i32) {
    client(broker)
        .await
        .controller_client()
        .unwrap()
        .create_topic(topic, partitions, 1, 5_000)
        .await
        .unwrap();
}

pub async fn produce(broker: &str, topic: &str, partition: i32, values: &[&str]) {
    produce_with(broker, topic, partition, values, BTreeMap::new()).await;
}

pub async fn produce_with(
    broker: &str,
    topic: &str,
    partition: i32,
    values: &[&str],
    headers: BTreeMap<String, Vec<u8>>,
) {
    let partition = client(broker)
        .await
        .partition_client(topic, partition, UnknownTopicHandling::Retry)
        .await
        .unwrap();
    let records = values
        .iter()
        .map(|value| Record {
            key: None,
            value: Some(value.as_bytes().to_vec()),
            headers: headers.clone(),
            timestamp: jaypay_common::producer::timestamp(time::OffsetDateTime::now_utc()),
        })
        .collect();
    partition
        .produce(records, Compression::NoCompression)
        .await
        .unwrap();
}

pub async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..600 {
        if done() {
            return;
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("{what} did not happen within 60 seconds");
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

#[allow(dead_code)]
pub async fn committed(broker: &str, group: &str, topic: &str, partitions: i32) -> Vec<(i32, i64)> {
    use rdkafka::consumer::Consumer as _;
    let (broker, group, topic) = (broker.to_owned(), group.to_owned(), topic.to_owned());
    tokio::task::spawn_blocking(move || {
        let asking: rdkafka::consumer::BaseConsumer = rdkafka::ClientConfig::new()
            .set("bootstrap.servers", broker)
            .set("group.id", group)
            .create()
            .unwrap();
        let mut asked = rdkafka::TopicPartitionList::new();
        for partition in 0..partitions {
            asked.add_partition(&topic, partition);
        }
        asking
            .committed_offsets(asked, Duration::from_secs(10))
            .map(|answered| {
                answered
                    .elements()
                    .iter()
                    .filter_map(|element| match element.offset() {
                        rdkafka::Offset::Offset(next) => Some((element.partition(), next)),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
    .await
    .unwrap()
}

#[allow(dead_code)]
pub async fn commits(
    broker: &str,
    group: &str,
    topic: &str,
    partitions: i32,
    expected: &[(i32, i64)],
) {
    let mut found = Vec::new();
    for _ in 0..200 {
        found = committed(broker, group, topic, partitions).await;
        if found == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("The group committed {found:?} and not {expected:?}");
}
