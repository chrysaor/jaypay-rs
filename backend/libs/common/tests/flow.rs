mod support;

use std::{collections::HashMap, time::Duration};

use jaypay_common::metrics::Metrics;
use jaypay_common::{
    flow::{FlowEvents, FlowOutcome, FlowStepEvent, TOPIC},
    trace_context,
};
use opentelemetry::{global, trace::TracerProvider};
use opentelemetry_sdk::{propagation::TraceContextPropagator, trace::SdkTracerProvider};
use rskafka::client::{
    ClientBuilder,
    partition::{OffsetAt, UnknownTopicHandling},
};
use support::{create_topic, kafka};
use time::OffsetDateTime;
use tracing_subscriber::layer::SubscriberExt;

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

#[tokio::test(flavor = "multi_thread")]
async fn sends_the_steps_of_a_flow_in_order_to_the_partition_the_java_producer_picks() {
    let (_kafka, broker) = kafka().await;
    create_topic(&broker, TOPIC, 3).await;
    let events = FlowEvents::start(&broker, &Metrics::default());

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

#[tokio::test(flavor = "multi_thread")]
async fn sends_a_step_with_the_trace_it_was_published_in() {
    let provider = SdkTracerProvider::builder().build();
    tracing::subscriber::set_global_default(
        tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test"))),
    )
    .unwrap();
    global::set_text_map_propagator(TraceContextPropagator::new());
    let (_kafka, broker) = kafka().await;
    create_topic(&broker, TOPIC, 3).await;
    let events = FlowEvents::start(&broker, &Metrics::default());
    let trace_id = "4bf92f3577b34da6a3ce929d0e0e4736";
    let caller = HashMap::from([(
        "traceparent".to_owned(),
        format!("00-{trace_id}-00f067aa0ba902b7-01"),
    )]);

    trace_context::continued(tracing::info_span!("recharge"), &caller)
        .in_scope(|| events.publish(step("r-7", "CHARGED")));

    let client = ClientBuilder::new(vec![broker]).build().await.unwrap();
    let partition = client
        .partition_client(TOPIC, 2, UnknownTopicHandling::Retry)
        .await
        .unwrap();
    let mut carried = None;
    for _ in 0..100 {
        if partition.get_offset(OffsetAt::Latest).await.unwrap() >= 1 {
            let (records, _) = partition
                .fetch_records(0, 1..1_000_000, 1_000)
                .await
                .unwrap();
            carried = records[0].record.headers.get("traceparent").cloned();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let carried = String::from_utf8(carried.expect("the record carries a traceparent")).unwrap();
    assert_eq!(carried.split('-').nth(1), Some(trace_id));
}

#[tokio::test(flavor = "multi_thread")]
async fn counts_a_step_that_kafka_did_not_take() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let silent = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((connection, _)) = listener.accept().await {
            held.push(connection);
        }
    });
    let metrics = Metrics::default();
    let events = FlowEvents::start(&silent, &metrics);

    events.publish(step("r-7", "REMITTANCE_REQUESTED"));

    let counted = r#"flow_steps_dropped_total{reason="kafka"} 1"#;
    for _ in 0..100 {
        if metrics.encode().contains(counted) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the dropped step is not counted: {}", metrics.encode());
}
