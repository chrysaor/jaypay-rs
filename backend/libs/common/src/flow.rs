use std::{collections::BTreeMap, time::Duration};

use chrono::{DateTime, SecondsFormat, Utc};
use rskafka::{
    client::{
        Client, ClientBuilder,
        partition::{Compression, PartitionClient, UnknownTopicHandling},
    },
    record::Record,
};
use serde::{Serialize, Serializer};
use tokio::{sync::mpsc, time::timeout};
use tracing::warn;

use crate::{
    consumer::{Consumer, Handler, Subscription},
    database::Database,
};

pub const TOPIC: &str = "jaypay.flow.events";
pub const SEND_TIMEOUT: Duration = Duration::from_secs(2);
const WAITING_STEPS: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FlowOutcome {
    InProgress,
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowStepEvent {
    pub flow_type: &'static str,
    pub flow_id: String,
    pub step: &'static str,
    pub service: &'static str,
    pub outcome: FlowOutcome,
    pub reason: Option<&'static str>,
    #[serde(serialize_with = "instant")]
    pub occurred_at: DateTime<Utc>,
    pub membership_id: Option<String>,
    pub amount: Option<i64>,
}

fn instant<S: Serializer>(at: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&at.to_rfc3339_opts(SecondsFormat::AutoSi, true))
}

#[derive(Clone)]
pub struct FlowEvents {
    steps: mpsc::Sender<FlowStepEvent>,
}

impl FlowEvents {
    pub fn start(bootstrap_servers: &str) -> Self {
        let (events, waiting) = Self::waiting();
        let brokers = bootstrap_servers
            .split(',')
            .map(str::trim)
            .filter(|broker| !broker.is_empty())
            .map(str::to_owned)
            .collect();
        tokio::spawn(send_in_order(brokers, waiting));
        events
    }

    pub fn waiting() -> (Self, mpsc::Receiver<FlowStepEvent>) {
        let (steps, waiting) = mpsc::channel(WAITING_STEPS);
        (Self { steps }, waiting)
    }

    pub fn publish(&self, event: FlowStepEvent) {
        if let Err(failure) = self.steps.try_send(event) {
            let event = match failure {
                mpsc::error::TrySendError::Full(event)
                | mpsc::error::TrySendError::Closed(event) => event,
            };
            warn!(
                step = event.step,
                flow_id = %event.flow_id,
                "Could not publish a flow step, because {WAITING_STEPS} steps wait for Kafka"
            );
        }
    }
}

pub fn consume_steps<H: Handler>(
    group: &'static str,
    bootstrap_servers: &str,
    database: Database,
    handler: H,
) -> Consumer {
    Consumer::start(
        Subscription::new(group, TOPIC, bootstrap_servers),
        database,
        handler,
    )
}

struct Producer {
    _client: Client,
    partitions: Vec<PartitionClient>,
}

async fn send_in_order(brokers: Vec<String>, mut waiting: mpsc::Receiver<FlowStepEvent>) {
    let mut producer = None;
    while let Some(event) = waiting.recv().await {
        let sent = timeout(SEND_TIMEOUT, send(&brokers, &mut producer, &event)).await;
        let failure = match sent {
            Ok(Ok(())) => continue,
            Ok(Err(failure)) => failure.to_string(),
            Err(_) => format!("Kafka did not answer within {SEND_TIMEOUT:?}"),
        };
        producer = None;
        warn!(step = event.step, flow_id = %event.flow_id, error = %failure, "Could not publish a flow step");
    }
}

async fn send(
    brokers: &[String],
    producer: &mut Option<Producer>,
    event: &FlowStepEvent,
) -> Result<(), rskafka::client::error::Error> {
    if producer.is_none() {
        *producer = Some(connect(brokers).await?);
    }
    let Some(producer) = producer.as_ref() else {
        unreachable!("the producer was just connected")
    };
    let key = event.flow_id.as_bytes();
    let partition = &producer.partitions[partition_for(key, producer.partitions.len())];
    let record = Record {
        key: Some(key.to_vec()),
        value: Some(serde_json::to_vec(event).expect("a flow step is JSON")),
        headers: BTreeMap::new(),
        timestamp: event.occurred_at,
    };
    partition
        .produce(vec![record], Compression::NoCompression)
        .await?;
    Ok(())
}

async fn connect(brokers: &[String]) -> Result<Producer, rskafka::client::error::Error> {
    let client = ClientBuilder::new(brokers.to_vec()).build().await?;
    let first = client
        .partition_client(TOPIC, 0, UnknownTopicHandling::Retry)
        .await?;
    let count = client
        .list_topics()
        .await?
        .into_iter()
        .find(|topic| topic.name == TOPIC)
        .map_or(1, |topic| topic.partitions.len().max(1));
    let mut partitions = vec![first];
    for partition in 1..count {
        let partition = i32::try_from(partition).expect("a topic has fewer than 2^31 partitions");
        partitions.push(
            client
                .partition_client(TOPIC, partition, UnknownTopicHandling::Retry)
                .await?,
        );
    }
    Ok(Producer {
        _client: client,
        partitions,
    })
}

fn partition_for(key: &[u8], partitions: usize) -> usize {
    (murmur2(key) & 0x7fff_ffff) as usize % partitions
}

fn murmur2(data: &[u8]) -> i32 {
    const SEED: u32 = 0x9747_b28c;
    const M: u32 = 0x5bd1_e995;
    const R: u32 = 24;
    let length = data.len();
    let mut h = SEED ^ length as u32;
    let (chunks, rest) = data.as_chunks::<4>();
    for chunk in chunks {
        let mut k = u32::from_le_bytes(*chunk);
        k = k.wrapping_mul(M);
        k ^= k >> R;
        k = k.wrapping_mul(M);
        h = h.wrapping_mul(M);
        h ^= k;
    }
    if rest.len() >= 3 {
        h ^= u32::from(rest[2]) << 16;
    }
    if rest.len() >= 2 {
        h ^= u32::from(rest[1]) << 8;
    }
    if !rest.is_empty() {
        h ^= u32::from(rest[0]);
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^= h >> 15;
    h as i32
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn hashes_a_key_the_way_the_java_producer_does() {
        assert_eq!(murmur2(b"21"), -973932308);
        assert_eq!(murmur2(b"foobar"), -790332482);
        assert_eq!(murmur2(b"a-little-bit-long-string"), -985981536);
        assert_eq!(murmur2(b"remittance-request-1"), 883902234);
        assert_eq!(murmur2(b"r-7"), -1956618432);
    }

    #[test]
    fn picks_the_partition_the_java_producer_picks() {
        assert_eq!(partition_for(b"a-little-bit-long-string", 3), 2);
        assert_eq!(partition_for(b"r-7", 3), 2);
        assert_eq!(partition_for(b"remittance-request-1", 3), 0);
        assert_eq!(partition_for(b"foobar", 1), 0);
    }

    #[test]
    fn writes_the_fields_the_java_record_writes_with_nulls_and_an_iso_instant() {
        let event = FlowStepEvent {
            flow_type: "REMITTANCE",
            flow_id: "r-1".into(),
            step: "REMITTANCE_REQUESTED",
            service: "remittance-service",
            outcome: FlowOutcome::Succeeded,
            reason: None,
            occurred_at: Utc.timestamp_opt(1_780_000_000, 120_000_000).unwrap(),
            membership_id: Some("7".into()),
            amount: Some(3000),
        };

        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"flowType":"REMITTANCE","flowId":"r-1","step":"REMITTANCE_REQUESTED","service":"remittance-service","outcome":"SUCCEEDED","reason":null,"occurredAt":"2026-05-28T20:26:40.120Z","membershipId":"7","amount":3000}"#
        );
    }
}
