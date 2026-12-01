use std::{net::TcpListener, time::Duration};

use chrono::Utc;
use jaypay_common::flow::{FlowEvents, FlowOutcome, FlowStepEvent, TOPIC};
use rskafka::client::{
    ClientBuilder,
    partition::{OffsetAt, UnknownTopicHandling},
};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{ContainerPort, WaitFor},
    runners::AsyncRunner,
};

const KAFKA: &str = "apache/kafka";
const KAFKA_TAG: &str =
    "4.4.0@sha256:833b867a9585a141da455dc2b57431c65cbccb27f11c91f694444cca9f777e0f";

async fn kafka() -> (ContainerAsync<GenericImage>, String) {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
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
        .with_env_var("KAFKA_NUM_PARTITIONS", "3")
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .unwrap();
    (container, format!("127.0.0.1:{port}"))
}

fn step(flow_id: &str, step: &'static str) -> FlowStepEvent {
    FlowStepEvent {
        flow_type: "REMITTANCE",
        flow_id: flow_id.into(),
        step,
        service: "remittance-service",
        outcome: FlowOutcome::Succeeded,
        reason: None,
        occurred_at: Utc::now(),
        membership_id: Some("7".into()),
        amount: Some(3000),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sends_the_steps_of_a_flow_in_order_to_the_partition_the_java_producer_picks() {
    let (_kafka, broker) = kafka().await;
    let events = FlowEvents::start(&broker);

    events.publish(step("r-7", "REMITTANCE_REQUESTED"));
    events.publish(step("r-7", "SENDER_DEBITED"));
    events.publish(step("r-7", "RECEIVER_CREDITED"));

    let client = ClientBuilder::new(vec![broker]).build().await.unwrap();
    let partition = client
        .partition_client(TOPIC, 2, UnknownTopicHandling::Retry)
        .await
        .unwrap();
    let mut steps = Vec::new();
    for _ in 0..100 {
        if partition.get_offset(OffsetAt::Latest).await.unwrap() >= 3 {
            let (records, _) = partition
                .fetch_records(0, 1..1_000_000, 1_000)
                .await
                .unwrap();
            for record in records {
                assert_eq!(record.record.key.as_deref(), Some(&b"r-7"[..]));
                let value: serde_json::Value =
                    serde_json::from_slice(record.record.value.as_deref().unwrap()).unwrap();
                assert_eq!(value["flowId"], "r-7");
                assert_eq!(value["service"], "remittance-service");
                steps.push(value["step"].as_str().unwrap().to_owned());
            }
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    assert_eq!(
        steps,
        [
            "REMITTANCE_REQUESTED",
            "SENDER_DEBITED",
            "RECEIVER_CREDITED"
        ]
    );
}
