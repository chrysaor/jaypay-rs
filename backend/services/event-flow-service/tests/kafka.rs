mod support;

use jaypay_common::flow::{FlowEvents, FlowOutcome, FlowStepEvent};
use jaypay_common::metrics::Metrics;
use reqwest::StatusCode;
use rskafka::{
    client::{
        ClientBuilder,
        partition::{Compression, UnknownTopicHandling},
    },
    record::Record,
};
use std::time::Duration;
use support::{EventFlow, Kafka, Postgres, TOPIC, flow_id};
use time::OffsetDateTime;
use tokio::time::sleep;

fn step(flow_id: &str, step: &'static str) -> FlowStepEvent {
    FlowStepEvent {
        flow_type: "REMITTANCE",
        flow_id: flow_id.into(),
        step,
        service: "remittance-service",
        outcome: FlowOutcome::Succeeded,
        reason: None,
        occurred_at: OffsetDateTime::now_utc(),
        membership_id: Some("7".into()),
        amount: Some(3000),
    }
}

async fn timeline_with(flows: &EventFlow, flow_id: &str, step_count: usize) -> String {
    for _ in 0..600 {
        let (status, body) = flows.get(&format!("/flows/REMITTANCE/{flow_id}")).await;
        if status == StatusCode::OK && body["stepCount"] == step_count {
            return flows.text(&format!("/flows/REMITTANCE/{flow_id}")).await.1;
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("the flow {flow_id} did not reach {step_count} steps within 60 seconds");
}

async fn read_through(flows: &EventFlow, records: i64) {
    for _ in 0..600 {
        let read = flows
            .rows("SELECT coalesce(sum(next_offset), 0)::bigint FROM kafka_consumer_offset")
            .await;
        if read == records {
            return;
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("the consumer did not read {records} records within 60 seconds");
}

async fn produce_raw(broker: &str, value: &str) {
    let client = ClientBuilder::new(vec![broker.to_owned()])
        .build()
        .await
        .unwrap();
    let partition = client
        .partition_client(TOPIC, 0, UnknownTopicHandling::Retry)
        .await
        .unwrap();
    partition
        .produce(
            vec![Record {
                key: None,
                value: Some(value.as_bytes().to_vec()),
                headers: Default::default(),
                timestamp: jaypay_common::producer::timestamp(time::OffsetDateTime::now_utc()),
            }],
            Compression::NoCompression,
        )
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn records_the_steps_its_producers_send_and_records_each_once_when_it_reads_the_topic_again_from_the_start()
 {
    let (kafka, postgres) = tokio::join!(Kafka::start(), Postgres::start());
    let flows = EventFlow::start_on(postgres).await;
    let events = FlowEvents::start(&kafka.from_host, &Metrics::default());
    let ids: Vec<String> = (0..6).map(|_| flow_id()).collect();
    for id in &ids {
        events.publish(step(id, "REMITTANCE_REQUESTED"));
        events.publish(step(id, "SENDER_DEBITED"));
    }

    let consumer = event_flow_service::consume(
        &kafka.from_host,
        flows.database.clone(),
        &Metrics::default(),
        flows.flows.clone(),
    );
    produce_raw(&kafka.from_host, "not a flow step").await;
    let mut first = Vec::new();
    for id in &ids {
        first.push(timeline_with(&flows, id, 2).await);
    }
    read_through(&flows, 13).await;
    consumer.stop();
    sqlx::query("DELETE FROM kafka_consumer_offset")
        .execute(flows.database.pool())
        .await
        .unwrap();

    let again = event_flow_service::consume(
        &kafka.from_host,
        flows.database.clone(),
        &Metrics::default(),
        flows.flows.clone(),
    );
    events.publish(step(&ids[0], "RECEIVER_CREDITED"));
    let finished = timeline_with(&flows, &ids[0], 3).await;
    read_through(&flows, 14).await;
    again.stop();

    assert!(finished.contains(r#""status":"SUCCEEDED""#), "{finished}");
    for (id, before) in ids.iter().zip(&first).skip(1) {
        assert_eq!(
            &flows.text(&format!("/flows/REMITTANCE/{id}")).await.1,
            before
        );
    }
    assert_eq!(flows.rows("SELECT count(*) FROM flow_step").await, 13);
    assert_eq!(flows.rows("SELECT count(*) FROM flow").await, 6);
    assert_eq!(
        flows
            .rows("SELECT count(DISTINCT consumer_group) FROM kafka_consumer_offset WHERE consumer_group = 'event-flow-service'")
            .await,
        1
    );
}
