mod support;

use std::time::Duration;

use chrono::Utc;
use jaypay_common::flow::{FlowEvents, FlowOutcome, FlowStepEvent, TOPIC};
use rskafka::client::{
    ClientBuilder,
    partition::{OffsetAt, UnknownTopicHandling},
};
use support::kafka;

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
