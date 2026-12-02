use std::{net::TcpListener, time::Duration};

use rskafka::{
    client::{ClientBuilder, partition::UnknownTopicHandling},
    record::Record,
};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{ContainerPort, WaitFor},
    runners::AsyncRunner,
};

const KAFKA: &str = "apache/kafka";
const KAFKA_TAG: &str =
    "4.4.0@sha256:833b867a9585a141da455dc2b57431c65cbccb27f11c91f694444cca9f777e0f";

const BROKER_PORTS: std::ops::Range<u16> = 20000..30000;
const STARTS: usize = 5;

fn free_broker_port() -> u16 {
    loop {
        let offset =
            uuid::Uuid::new_v4().as_u128() % u128::from(BROKER_PORTS.end - BROKER_PORTS.start);
        let port = BROKER_PORTS.start + u16::try_from(offset).unwrap();
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

pub async fn kafka() -> (ContainerAsync<GenericImage>, String) {
    let mut failures = Vec::new();
    for _ in 0..STARTS {
        let port = free_broker_port();
        let started = GenericImage::new(KAFKA, KAFKA_TAG)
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
            .with_env_var("KAFKA_HEAP_OPTS", "-Xms256m -Xmx256m")
            .with_startup_timeout(Duration::from_secs(120))
            .start()
            .await;
        match started {
            Ok(container) => return (container, format!("127.0.0.1:{port}")),
            Err(failure)
                if ["address already in use", "port is already allocated"]
                    .iter()
                    .any(|taken| failure.to_string().contains(taken)) =>
            {
                failures.push(failure.to_string());
            }
            Err(failure) => panic!("Kafka did not start: {failure}"),
        }
    }
    panic!("Kafka found no free port in {STARTS} starts: {failures:?}");
}

pub async fn one_partition_topic(broker: &str, topic: &str) {
    ClientBuilder::new(vec![broker.to_owned()])
        .build()
        .await
        .unwrap()
        .controller_client()
        .unwrap()
        .create_topic(topic, 1, 1, 5_000)
        .await
        .unwrap();
}

pub async fn records(broker: &str, topic: &str) -> Vec<Record> {
    let partition = ClientBuilder::new(vec![broker.to_owned()])
        .build()
        .await
        .unwrap()
        .partition_client(topic, 0, UnknownTopicHandling::Retry)
        .await
        .unwrap();
    let (records, _) = partition
        .fetch_records(0, 1..1_000_000, 1_000)
        .await
        .unwrap();
    records.into_iter().map(|record| record.record).collect()
}
