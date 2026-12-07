mod support;

use std::{collections::HashMap, time::Duration};

use jaypay_common::metrics::Metrics;
use jaypay_common::producer::Producer;
use rskafka::client::partition::{OffsetAt, UnknownTopicHandling};
use support::{client, create_topic, kafka};
use time::OffsetDateTime;

const TOPIC: &str = "jaypay.producer.test";

#[tokio::test(flavor = "multi_thread")]
async fn returns_once_kafka_holds_the_record_in_the_partition_the_java_producer_picks() {
    let (_kafka, broker) = kafka().await;
    create_topic(&broker, TOPIC, 3).await;
    let metrics = Metrics::default();
    let producer = Producer::new(&broker, TOPIC, &metrics);

    let mut failed = Vec::new();
    tokio::time::timeout(Duration::from_secs(30), async {
        while let Err(failure) = producer
            .send(
                b"r-7",
                br#"{"amount":700}"#.to_vec(),
                OffsetDateTime::now_utc(),
                &HashMap::from([("traceparent".to_owned(), "00-a-b-01".to_owned())]),
            )
            .await
        {
            failed.push(failure.to_string());
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("Kafka acknowledged no record within 30 seconds: {failed:?}"));

    let partition = client(&broker)
        .await
        .partition_client(TOPIC, 2, UnknownTopicHandling::Retry)
        .await
        .unwrap();
    assert!(partition.get_offset(OffsetAt::Latest).await.unwrap() >= 1);
    let (records, _) = partition
        .fetch_records(0, 1..1_000_000, 1_000)
        .await
        .unwrap();
    assert_eq!(records[0].record.key.as_deref(), Some(&b"r-7"[..]));
    assert_eq!(
        records[0].record.value.as_deref(),
        Some(&br#"{"amount":700}"#[..])
    );
    assert_eq!(
        records[0]
            .record
            .headers
            .get("traceparent")
            .map(Vec::as_slice),
        Some(&b"00-a-b-01"[..])
    );
    assert!(metrics.encode().contains(&format!(
        "kafka_producer_records_sent_total{{topic=\"{TOPIC}\"}} 1\n"
    )));
}

#[tokio::test(flavor = "multi_thread")]
async fn fails_when_no_broker_answers() {
    let metrics = Metrics::default();
    let producer = Producer::new("127.0.0.1:9", TOPIC, &metrics);

    let sent = tokio::time::timeout(
        Duration::from_secs(30),
        producer.send(
            b"r-7",
            b"{}".to_vec(),
            OffsetDateTime::now_utc(),
            &HashMap::new(),
        ),
    )
    .await
    .expect("the send gave up within 30 seconds");

    assert!(sent.is_err());
    assert!(
        !metrics
            .encode()
            .contains("kafka_producer_records_sent_total{")
    );
}
