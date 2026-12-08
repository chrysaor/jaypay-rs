use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::Duration,
};

use opentelemetry::{global, propagation::Extractor};
use rskafka::{
    BackoffConfig,
    client::{
        Client, ClientBuilder,
        error::{Error as KafkaError, ProtocolError},
        partition::{OffsetAt, PartitionClient, UnknownTopicHandling},
    },
    record::RecordAndOffset,
};
use tokio::{
    task::{AbortHandle, JoinSet},
    time::sleep,
};
use tracing::{Instrument, info_span, warn};
use tracing_opentelemetry::OpenTelemetrySpanExt;

use crate::{database::Database, metrics::Metrics};

pub const FETCH_BYTES: i32 = 1_048_576;
pub const FETCH_WAIT_MS: i32 = 500;
pub const TOPIC_REFRESH: Duration = Duration::from_secs(5);
pub const FIRST_RETRY: Duration = Duration::from_millis(500);
pub const LAST_RETRY: Duration = Duration::from_secs(30);
pub const TRIES_BEFORE_PARKING: u32 = 8;

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Later,
    Never(String),
}

pub trait Handler: Send + Sync + 'static {
    fn handle(&self, value: Option<&[u8]>) -> impl Future<Output = Result<(), Refused>> + Send;
}

#[derive(Clone, Debug)]
pub struct Subscription {
    pub group: &'static str,
    pub topic: &'static str,
    pub brokers: Vec<String>,
    pub tries_before_parking: u32,
}

impl Subscription {
    pub fn new(group: &'static str, topic: &'static str, bootstrap_servers: &str) -> Self {
        Self {
            group,
            topic,
            brokers: bootstrap_servers
                .split(',')
                .map(str::trim)
                .filter(|broker| !broker.is_empty())
                .map(str::to_owned)
                .collect(),
            tries_before_parking: TRIES_BEFORE_PARKING,
        }
    }

    pub fn parking_after(mut self, tries: u32) -> Self {
        self.tries_before_parking = tries.max(1);
        self
    }
}

pub struct Consumer {
    reading: AbortHandle,
}

impl Consumer {
    pub fn start<H: Handler>(
        subscription: Subscription,
        database: Database,
        metrics: &Metrics,
        handler: H,
    ) -> Self {
        let offsets = Offsets {
            database,
            group: subscription.group,
            topic: subscription.topic,
            tries_before_parking: subscription.tries_before_parking,
        };
        let reading = tokio::spawn(read_every_partition(
            subscription,
            offsets,
            metrics.clone(),
            Arc::new(handler),
        ));
        Self {
            reading: reading.abort_handle(),
        }
    }

    pub fn stop(&self) {
        self.reading.abort();
    }
}

#[derive(Clone)]
struct Offsets {
    database: Database,
    group: &'static str,
    topic: &'static str,
    tries_before_parking: u32,
}

impl Offsets {
    async fn next(&self, partition: i32) -> Result<Option<i64>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT next_offset FROM kafka_consumer_offset \
             WHERE consumer_group = $1 AND topic = $2 AND kafka_partition = $3",
        )
        .bind(self.group)
        .bind(self.topic)
        .bind(partition)
        .fetch_optional(&mut *self.database.acquire().await?)
        .await
    }

    async fn store(&self, partition: i32, next: i64) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO kafka_consumer_offset (consumer_group, topic, kafka_partition, next_offset) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (consumer_group, topic, kafka_partition) \
             DO UPDATE SET next_offset = excluded.next_offset",
        )
        .bind(self.group)
        .bind(self.topic)
        .bind(partition)
        .bind(next)
        .execute(&mut *self.database.acquire().await?)
        .await?;
        Ok(())
    }

    async fn park(
        &self,
        partition: i32,
        record: &RecordAndOffset,
        error: &str,
        tries: u32,
    ) -> Result<(), sqlx::Error> {
        let mut transaction = self.database.begin().await?;
        sqlx::query(
            "INSERT INTO kafka_parked_record \
             (consumer_group, topic, kafka_partition, kafka_offset, record_value, error, tries) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (consumer_group, topic, kafka_partition, kafka_offset) DO NOTHING",
        )
        .bind(self.group)
        .bind(self.topic)
        .bind(partition)
        .bind(record.offset)
        .bind(record.record.value.as_deref())
        .bind(error)
        .bind(i32::try_from(tries).unwrap_or(i32::MAX))
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "INSERT INTO kafka_consumer_offset (consumer_group, topic, kafka_partition, next_offset) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (consumer_group, topic, kafka_partition) \
             DO UPDATE SET next_offset = greatest(kafka_consumer_offset.next_offset, excluded.next_offset)",
        )
        .bind(self.group)
        .bind(self.topic)
        .bind(partition)
        .bind(record.offset + 1)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await
    }
}

fn backoff() -> BackoffConfig {
    BackoffConfig {
        init_backoff: Duration::from_millis(100),
        max_backoff: Duration::from_secs(5),
        base: 3.,
        deadline: Some(Duration::from_secs(30)),
    }
}

async fn read_every_partition<H: Handler>(
    subscription: Subscription,
    offsets: Offsets,
    metrics: Metrics,
    handler: Arc<H>,
) {
    let mut partitions = JoinSet::new();
    let mut reading = HashMap::new();
    let mut client: Option<Client> = None;
    loop {
        while let Some(ended) = partitions.try_join_next_with_id() {
            let id = ended.map_or_else(|failure| failure.id(), |(id, ())| id);
            if let Some(partition) = reading.remove(&id) {
                warn!(
                    topic = subscription.topic,
                    partition, "Reading a partition stopped, and starts again at its stored offset"
                );
            }
        }
        if client.is_none() {
            match ClientBuilder::new(subscription.brokers.clone())
                .backoff_config(backoff())
                .build()
                .await
            {
                Ok(connected) => client = Some(connected),
                Err(failure) => warn!(
                    topic = subscription.topic,
                    error = %failure,
                    "Could not connect to Kafka to read a topic"
                ),
            }
        }
        if let Some(connected) = &client {
            match partitions_of(connected, subscription.topic).await {
                Ok(found) => {
                    for partition in found {
                        if reading.values().any(|read| *read == partition) {
                            continue;
                        }
                        match connected
                            .partition_client(
                                subscription.topic,
                                partition,
                                UnknownTopicHandling::Retry,
                            )
                            .await
                        {
                            Ok(partition_client) => {
                                let started = partitions.spawn(read_partition(
                                    partition_client,
                                    subscription.group,
                                    offsets.clone(),
                                    metrics.clone(),
                                    handler.clone(),
                                ));
                                reading.insert(started.id(), partition);
                            }
                            Err(failure) => warn!(
                                topic = subscription.topic,
                                partition,
                                error = %failure,
                                "Could not reach the leader of a partition"
                            ),
                        }
                    }
                }
                Err(failure) => {
                    warn!(topic = subscription.topic, error = %failure, "Could not list the partitions of a topic");
                    client = None;
                }
            }
        }
        sleep(TOPIC_REFRESH).await;
    }
}

async fn partitions_of(client: &Client, topic: &str) -> Result<Vec<i32>, KafkaError> {
    Ok(client
        .list_topics()
        .await?
        .into_iter()
        .find(|found| found.name == topic)
        .map(|found| found.partitions.into_iter().collect())
        .unwrap_or_default())
}

async fn read_partition<H: Handler>(
    client: PartitionClient,
    group: &'static str,
    offsets: Offsets,
    metrics: Metrics,
    handler: Arc<H>,
) {
    let partition = client.partition();
    let topic = offsets.topic;
    let mut next = until_done(|| offsets.next(partition), "read the offset of").await;
    loop {
        let offset = match next {
            Some(offset) => offset,
            None => match client.get_offset(OffsetAt::Earliest).await {
                Ok(earliest) => earliest,
                Err(failure) => {
                    warn!(topic, partition, error = %failure, "Could not read the earliest offset of a partition");
                    sleep(FIRST_RETRY).await;
                    continue;
                }
            },
        };
        let (records, end) = match client
            .fetch_records(offset, 1..FETCH_BYTES, FETCH_WAIT_MS)
            .await
        {
            Ok(fetched) => fetched,
            Err(KafkaError::ServerError {
                protocol_error: ProtocolError::OffsetOutOfRange,
                ..
            }) => {
                warn!(
                    topic,
                    partition,
                    offset,
                    "Kafka no longer holds the next record of a partition, so reading starts again at the earliest"
                );
                next = None;
                continue;
            }
            Err(failure) => {
                warn!(topic, partition, error = %failure, "Could not fetch the records of a partition");
                sleep(FIRST_RETRY).await;
                next = Some(offset);
                continue;
            }
        };
        metrics.behind(group, topic, partition, end - offset);
        let mut handled = None;
        for record in records.iter().filter(|record| record.offset >= offset) {
            let span = info_span!(
                "kafka consumer",
                otel.name = format!("{topic} process"),
                otel.kind = "consumer",
                messaging.system = "kafka",
                messaging.operation = "process",
                messaging.destination.name = topic,
                messaging.consumer.group.name = group,
                messaging.destination.partition.id = partition,
                messaging.kafka.offset = record.offset,
            );
            let _ = span.set_parent(global::get_text_map_propagator(|propagator| {
                propagator.extract(&Headers(&record.record.headers))
            }));
            let parked = handle_or_park(handler.as_ref(), &offsets, partition, record)
                .instrument(span)
                .await;
            if parked {
                metrics.parked(group, topic, partition);
            }
            metrics.handled(group, topic, partition);
            metrics.behind(group, topic, partition, end - record.offset - 1);
            handled = Some(record.offset + 1);
        }
        if let Some(after) = handled {
            until_done(|| offsets.store(partition, after), "store the offset of").await;
            next = Some(after);
        } else {
            next = Some(offset);
        }
    }
}

async fn handle_or_park<H: Handler>(
    handler: &H,
    offsets: &Offsets,
    partition: i32,
    record: &RecordAndOffset,
) -> bool {
    let mut wait = FIRST_RETRY;
    let mut tries = 0_u32;
    loop {
        tries = tries.saturating_add(1);
        let error = match handler.handle(record.record.value.as_deref()).await {
            Ok(()) => return false,
            Err(Refused::Never(error)) => error,
            Err(Refused::Later) if tries.is_multiple_of(offsets.tries_before_parking) => {
                format!("The handler asked {tries} times to get the record again later")
            }
            Err(Refused::Later) => {
                sleep(wait).await;
                wait = (wait * 2).min(LAST_RETRY);
                continue;
            }
        };
        match offsets.park(partition, record, &error, tries).await {
            Ok(()) => {
                warn!(
                    topic = offsets.topic,
                    partition,
                    offset = record.offset,
                    error,
                    tries,
                    "Parked a record that its handler does not take, and went on to the next"
                );
                return true;
            }
            Err(failure) => {
                crate::database::noted(&failure);
                warn!(error = %failure, "Could not park a record, and will hand it to its handler again");
                sleep(wait).await;
                wait = (wait * 2).min(LAST_RETRY);
            }
        }
    }
}

async fn until_done<T, F: Future<Output = Result<T, sqlx::Error>>>(
    attempt: impl Fn() -> F,
    what: &'static str,
) -> T {
    let mut wait = FIRST_RETRY;
    loop {
        match attempt().await {
            Ok(value) => return value,
            Err(failure) => {
                crate::database::noted(&failure);
                warn!(error = %failure, "Could not {what} a partition, and will try again");
                sleep(wait).await;
                wait = (wait * 2).min(LAST_RETRY);
            }
        }
    }
}

struct Headers<'a>(&'a BTreeMap<String, Vec<u8>>);

impl Extractor for Headers<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0
            .get(key)
            .and_then(|value| std::str::from_utf8(value).ok())
    }

    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(String::as_str).collect()
    }
}
