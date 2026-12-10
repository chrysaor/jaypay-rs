use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    time::Duration,
};

use rskafka::chrono::{DateTime, Utc};
use rskafka::{
    client::{
        Client, ClientBuilder,
        partition::{Compression, PartitionClient, UnknownTopicHandling},
    },
    record::Record,
};
use time::OffsetDateTime;
use tokio::{sync::Mutex, time::timeout};

use crate::metrics::Metrics;

pub const SEND_TIMEOUT: Duration = Duration::from_secs(2);

pub struct Producer {
    brokers: Vec<String>,
    topic: &'static str,
    metrics: Metrics,
    connected: Mutex<Option<Connected>>,
}

struct Connected {
    _client: Client,
    partitions: Vec<PartitionClient>,
}

pub struct Keyed {
    pub key: Vec<u8>,
    pub value: Vec<u8>,
    pub at: OffsetDateTime,
    pub trace: HashMap<String, String>,
}

#[derive(Debug)]
pub struct NotSent(String);

impl fmt::Display for NotSent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotSent {}

impl Producer {
    pub fn new(bootstrap_servers: &str, topic: &'static str, metrics: &Metrics) -> Self {
        Self {
            brokers: bootstrap_servers
                .split(',')
                .map(str::trim)
                .filter(|broker| !broker.is_empty())
                .map(str::to_owned)
                .collect(),
            topic,
            metrics: metrics.clone(),
            connected: Mutex::new(None),
        }
    }

    pub async fn send(
        &self,
        key: &[u8],
        value: Vec<u8>,
        at: OffsetDateTime,
        trace: &HashMap<String, String>,
    ) -> Result<(), NotSent> {
        let mut connected = self.connected.lock().await;
        let sent = timeout(
            SEND_TIMEOUT,
            self.produce(&mut connected, key, value, at, trace),
        )
        .await;
        let failure = match sent {
            Ok(Ok(())) => {
                self.metrics.produced(self.topic);
                return Ok(());
            }
            Ok(Err(failure)) => failure.to_string(),
            Err(_) => format!("Kafka did not answer within {SEND_TIMEOUT:?}"),
        };
        *connected = None;
        Err(NotSent(format!(
            "Could not send a record to {}: {failure}",
            self.topic
        )))
    }

    pub async fn send_all(&self, records: Vec<Keyed>) -> Result<(), NotSent> {
        if records.is_empty() {
            return Ok(());
        }
        let count = records.len();
        let mut connected = self.connected.lock().await;
        let sent = timeout(SEND_TIMEOUT, self.produce_all(&mut connected, records)).await;
        let failure = match sent {
            Ok(Ok(())) => {
                for _ in 0..count {
                    self.metrics.produced(self.topic);
                }
                return Ok(());
            }
            Ok(Err(failure)) => failure.to_string(),
            Err(_) => format!("Kafka did not answer within {SEND_TIMEOUT:?}"),
        };
        *connected = None;
        Err(NotSent(format!(
            "Could not send {count} records to {}: {failure}",
            self.topic
        )))
    }

    async fn produce_all(
        &self,
        connected: &mut Option<Connected>,
        records: Vec<Keyed>,
    ) -> Result<(), rskafka::client::error::Error> {
        if connected.is_none() {
            *connected = Some(self.connect().await?);
        }
        let Some(connected) = connected.as_ref() else {
            unreachable!("the producer was just connected")
        };
        let mut of_partition: BTreeMap<usize, Vec<Record>> = BTreeMap::new();
        for record in records {
            of_partition
                .entry(partition_for(&record.key, connected.partitions.len()))
                .or_default()
                .push(Record {
                    key: Some(record.key),
                    value: Some(record.value),
                    headers: record
                        .trace
                        .into_iter()
                        .map(|(name, value)| (name, value.into_bytes()))
                        .collect::<BTreeMap<_, _>>(),
                    timestamp: timestamp(record.at),
                });
        }
        for (partition, records) in of_partition {
            connected.partitions[partition]
                .produce(records, Compression::NoCompression)
                .await?;
        }
        Ok(())
    }

    async fn produce(
        &self,
        connected: &mut Option<Connected>,
        key: &[u8],
        value: Vec<u8>,
        at: OffsetDateTime,
        trace: &HashMap<String, String>,
    ) -> Result<(), rskafka::client::error::Error> {
        if connected.is_none() {
            *connected = Some(self.connect().await?);
        }
        let Some(connected) = connected.as_ref() else {
            unreachable!("the producer was just connected")
        };
        let partition = &connected.partitions[partition_for(key, connected.partitions.len())];
        let record = Record {
            key: Some(key.to_vec()),
            value: Some(value),
            headers: trace
                .iter()
                .map(|(name, value)| (name.clone(), value.clone().into_bytes()))
                .collect::<BTreeMap<_, _>>(),
            timestamp: timestamp(at),
        };
        partition
            .produce(vec![record], Compression::NoCompression)
            .await?;
        Ok(())
    }

    async fn connect(&self) -> Result<Connected, rskafka::client::error::Error> {
        let client = ClientBuilder::new(self.brokers.clone()).build().await?;
        let first = client
            .partition_client(self.topic, 0, UnknownTopicHandling::Retry)
            .await?;
        let count = client
            .list_topics()
            .await?
            .into_iter()
            .find(|topic| topic.name == self.topic)
            .map_or(1, |topic| topic.partitions.len().max(1));
        let mut partitions = vec![first];
        for partition in 1..count {
            let partition =
                i32::try_from(partition).expect("a topic has fewer than 2^31 partitions");
            partitions.push(
                client
                    .partition_client(self.topic, partition, UnknownTopicHandling::Retry)
                    .await?,
            );
        }
        Ok(Connected {
            _client: client,
            partitions,
        })
    }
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

pub fn timestamp(at: OffsetDateTime) -> DateTime<Utc> {
    DateTime::from_timestamp(at.unix_timestamp(), at.nanosecond()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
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
}
