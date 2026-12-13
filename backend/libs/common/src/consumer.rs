use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use opentelemetry::{global, propagation::Extractor};
use rdkafka::{
    ClientConfig, ClientContext, Message, Offset, Statistics, TopicPartitionList,
    config::RDKafkaLogLevel,
    consumer::{
        BaseConsumer, Consumer as _, ConsumerContext, Rebalance, StreamConsumer,
        stream_consumer::StreamPartitionQueue,
    },
    error::{KafkaError, KafkaResult},
    message::{Headers as _, OwnedMessage},
};
use tokio::{
    runtime::Handle,
    task::{AbortHandle, JoinHandle, spawn_blocking, yield_now},
    time::{sleep, timeout},
};
use tracing::{Instrument, debug, info, info_span, warn};
use tracing_opentelemetry::OpenTelemetrySpanExt;

use crate::{database::Database, metrics::Metrics};

pub const FETCH_KILOBYTES: &str = "1024";
pub const FETCH_WAIT_MS: &str = "500";
pub const TOPIC_REFRESH_MS: &str = "5000";
pub const OFFSETS_COMMITTED_EVERY_MS: &str = "1000";
pub const BEHIND_COUNTED_EVERY_MS: &str = "1000";
pub const MEMBER_MISSED_AFTER_MS: &str = "10000";
pub const QUEUE_ASKED_EVERY: Duration = Duration::from_secs(1);
pub const ASSIGNMENT_FOLLOWED_EVERY: Duration = Duration::from_secs(10);
pub const KAFKA_ANSWERS_WITHIN: Duration = Duration::from_secs(10);
pub const FIRST_RETRY: Duration = Duration::from_millis(500);
const ERRORS_TOLD_EVERY: Duration = Duration::from_secs(10);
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
    partitions: Arc<Partitions>,
    group: &'static str,
    topic: &'static str,
    metrics: Metrics,
}

impl Consumer {
    pub fn start<H: Handler>(
        subscription: Subscription,
        database: Database,
        metrics: &Metrics,
        handler: H,
    ) -> Self {
        let partitions = Arc::new(Partitions::default());
        let (group, topic) = (subscription.group, subscription.topic);
        let reading = tokio::spawn(read_the_topic(
            subscription,
            database,
            metrics.clone(),
            Arc::new(handler),
            partitions.clone(),
        ));
        Self {
            reading: reading.abort_handle(),
            partitions,
            group,
            topic,
            metrics: metrics.clone(),
        }
    }

    pub fn stop(&self) {
        self.partitions.stopped.store(true, Ordering::SeqCst);
        self.reading.abort();
        for (_, read) in held(&self.partitions.read).drain() {
            read.abort();
        }
        if self.partitions.counted.load(Ordering::SeqCst) {
            self.metrics.partitions_read(self.group, self.topic, 0);
        }
    }
}

#[derive(Default)]
struct Partitions {
    read: Mutex<HashMap<i32, JoinHandle<()>>>,
    at: Mutex<HashMap<i32, i64>>,
    back_to: Mutex<HashMap<i32, i64>>,
    ends: Mutex<HashMap<i32, i64>>,
    stopped: AtomicBool,
    counted: AtomicBool,
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

type Reader<H> = StreamConsumer<Reading<H>>;

struct Reading<H: Handler> {
    group: &'static str,
    topic: &'static str,
    tries_before_parking: u32,
    database: Database,
    metrics: Metrics,
    handler: Arc<H>,
    partitions: Arc<Partitions>,
    runtime: Handle,
    reader: OnceLock<Weak<Reader<H>>>,
    split: Mutex<HashMap<i32, StreamPartitionQueue<Reading<H>>>>,
}

impl<H: Handler> ClientContext for Reading<H> {
    fn log(&self, level: RDKafkaLogLevel, facility: &str, message: &str) {
        match level {
            RDKafkaLogLevel::Emerg
            | RDKafkaLogLevel::Alert
            | RDKafkaLogLevel::Critical
            | RDKafkaLogLevel::Error
            | RDKafkaLogLevel::Warning => {
                warn!(topic = self.topic, facility, "The Kafka client: {message}");
            }
            _ => debug!(topic = self.topic, facility, "The Kafka client: {message}"),
        }
    }

    fn error(&self, error: KafkaError, reason: &str) {
        warn!(topic = self.topic, error = %error, "The Kafka client failed: {reason}");
    }

    fn stats(&self, statistics: Statistics) {
        let Some(topic) = statistics.topics.get(self.topic) else {
            return;
        };
        for counted in topic.partitions.values() {
            let partition = counted.partition;
            if !held(&self.partitions.read).contains_key(&partition) {
                continue;
            }
            if counted.hi_offset < 0 {
                continue;
            }
            held(&self.partitions.ends).insert(partition, counted.hi_offset);
            if held(&self.partitions.at).contains_key(&partition) {
                self.count_behind(partition);
            } else if counted.consumer_lag >= 0 {
                self.metrics
                    .behind(self.group, self.topic, partition, counted.consumer_lag);
            } else if counted.lo_offset >= 0 {
                self.metrics.behind(
                    self.group,
                    self.topic,
                    partition,
                    counted.hi_offset - counted.lo_offset,
                );
            }
        }
    }
}

impl<H: Handler> ConsumerContext for Reading<H> {
    fn pre_rebalance(&self, _: &BaseConsumer<Self>, rebalance: &Rebalance<'_>) {
        match rebalance {
            Rebalance::Assign(given) => {
                let Some(reader) = self.reader.get().and_then(Weak::upgrade) else {
                    return;
                };
                for partition in self.of_the_topic(given) {
                    if self.partitions.stopped.load(Ordering::SeqCst) || self.reads(partition) {
                        continue;
                    }
                    if let Some(queue) = reader.split_partition_queue(self.topic, partition) {
                        held(&self.split).insert(partition, queue);
                    }
                }
            }
            Rebalance::Revoke(taken) => {
                for partition in self.of_the_topic(taken) {
                    self.stop_reading(partition);
                }
            }
            Rebalance::Error(failure) => {
                warn!(topic = self.topic, error = %failure, "The group could not share the partitions, and the partitions it still gives this member are read on");
            }
        }
    }

    fn post_rebalance(&self, consumer: &BaseConsumer<Self>, rebalance: &Rebalance<'_>) {
        if let Rebalance::Assign(given) = rebalance {
            for partition in self.of_the_topic(given) {
                if !self.reads(partition) {
                    self.goes_back_nowhere(partition);
                }
                self.start_reading(partition);
            }
        }
        match consumer.assignment() {
            Ok(assigned) => self.follow(&self.of_the_topic(&assigned)),
            Err(failure) => {
                warn!(topic = self.topic, error = %failure, "Could not read which partitions the group gives this member");
            }
        }
        self.count_partitions_read();
    }
}

impl<H: Handler> Reading<H> {
    fn of_the_topic(&self, list: &TopicPartitionList) -> Vec<i32> {
        list.elements()
            .iter()
            .filter(|element| element.topic() == self.topic)
            .map(|element| element.partition())
            .collect()
    }

    fn follow(&self, assigned: &[i32]) {
        held(&self.partitions.back_to).retain(|partition, _| assigned.contains(partition));
        let read: Vec<i32> = held(&self.partitions.read).keys().copied().collect();
        for partition in read {
            if !assigned.contains(&partition) {
                self.stop_reading(partition);
            }
        }
        for &partition in assigned {
            let running = held(&self.partitions.read)
                .get(&partition)
                .is_some_and(|read| !read.is_finished());
            if !running {
                self.start_reading(partition);
            }
        }
    }

    fn reads(&self, partition: i32) -> bool {
        held(&self.partitions.read).contains_key(&partition)
    }

    fn goes_back_to(&self, partition: i32, offset: i64) -> bool {
        let at = held(&self.partitions.at).get(&partition).copied();
        let mut back_to = held(&self.partitions.back_to);
        let waiting = back_to.get(&partition).copied();
        let lowest = [Some(offset), at, waiting]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(offset);
        back_to.insert(partition, lowest);
        waiting.is_some()
    }

    fn going_back_to(&self, partition: i32) -> Option<i64> {
        held(&self.partitions.back_to).get(&partition).copied()
    }

    fn went_back(&self, partition: i32, offset: i64) -> bool {
        let mut back_to = held(&self.partitions.back_to);
        if back_to.get(&partition) == Some(&offset) {
            back_to.remove(&partition);
            held(&self.partitions.at).insert(partition, offset);
            return true;
        }
        false
    }

    fn goes_back_nowhere(&self, partition: i32) {
        held(&self.partitions.back_to).remove(&partition);
    }

    fn stop_reading(&self, partition: i32) {
        if let Some(read) = held(&self.partitions.read).remove(&partition) {
            read.abort();
        }
        held(&self.partitions.back_to).remove(&partition);
        held(&self.split).remove(&partition);
        self.count_partitions_read();
        held(&self.partitions.at).remove(&partition);
        held(&self.partitions.ends).remove(&partition);
        self.metrics.behind(self.group, self.topic, partition, 0);
        info!(
            topic = self.topic,
            partition, "The group gave a partition to another member"
        );
    }

    fn start_reading(&self, partition: i32) {
        let split = held(&self.split).remove(&partition);
        let Some(reader) = self.reader.get().and_then(Weak::upgrade) else {
            return;
        };
        let topic = self.topic;
        let mut reading = held(&self.partitions.read);
        if self.partitions.stopped.load(Ordering::SeqCst) {
            return;
        }
        let at = held(&self.partitions.at).get(&partition).copied();
        if reading.contains_key(&partition)
            && let Some(at) = at
        {
            self.goes_back_to(partition, at);
        }
        let read = match reading.remove(&partition) {
            None => {
                let Some(queue) = split.or_else(|| reader.split_partition_queue(topic, partition))
                else {
                    warn!(
                        topic,
                        partition, "The group gave a partition that the client does not know"
                    );
                    return;
                };
                self.runtime.spawn(read_partition(reader, queue, partition))
            }
            Some(before) => {
                before.abort();
                self.runtime.spawn(async move {
                    let _ = before.await;
                    let Some(queue) = reader.split_partition_queue(topic, partition) else {
                        warn!(
                            topic,
                            partition, "The client no longer knows a partition the group gave"
                        );
                        return;
                    };
                    read_partition(reader, queue, partition).await;
                })
            }
        };
        reading.insert(partition, read);
        drop(reading);
        info!(
            topic,
            partition, "The group gave a partition to this member"
        );
        self.count_partitions_read();
    }

    fn count_partitions_read(&self) {
        let partitions = held(&self.partitions.read).len();
        self.partitions.counted.store(true, Ordering::SeqCst);
        self.metrics
            .partitions_read(self.group, self.topic, partitions);
    }

    fn count_behind(&self, partition: i32) {
        let end = held(&self.partitions.ends).get(&partition).copied();
        let at = held(&self.partitions.at).get(&partition).copied();
        if let (Some(end), Some(at)) = (end, at) {
            self.metrics
                .behind(self.group, self.topic, partition, end - at);
        }
    }

    fn is_at(&self, partition: i32, offset: i64) {
        let read = {
            let reading = held(&self.partitions.read);
            let read = reading.contains_key(&partition);
            if read {
                held(&self.partitions.at).insert(partition, offset);
            }
            read
        };
        if read {
            self.count_behind(partition);
        }
    }

    async fn left_by_the_release_before(&self, partition: i32) -> Result<Option<i64>, sqlx::Error> {
        let stored = sqlx::query_scalar(
            "SELECT next_offset FROM kafka_consumer_offset \
             WHERE consumer_group = $1 AND topic = $2 AND kafka_partition = $3",
        )
        .bind(self.group)
        .bind(self.topic)
        .bind(partition)
        .fetch_optional(&mut *self.database.acquire().await?)
        .await;
        match stored {
            Err(failure)
                if failure
                    .as_database_error()
                    .and_then(|refused| refused.code())
                    .as_deref()
                    == Some(NO_SUCH_TABLE) =>
            {
                Ok(None)
            }
            other => other,
        }
    }

    async fn park(
        &self,
        partition: i32,
        offset: i64,
        value: Option<&[u8]>,
        error: &str,
        tries: u32,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO kafka_parked_record \
             (consumer_group, topic, kafka_partition, kafka_offset, record_value, error, tries) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (consumer_group, topic, kafka_partition, kafka_offset) DO NOTHING",
        )
        .bind(self.group)
        .bind(self.topic)
        .bind(partition)
        .bind(offset)
        .bind(value)
        .bind(error)
        .bind(i32::try_from(tries).unwrap_or(i32::MAX))
        .execute(&mut *self.database.acquire().await?)
        .await?;
        Ok(())
    }

    async fn starts_where_the_release_before_stopped(
        &self,
        reader: &Arc<Reader<H>>,
        partition: i32,
    ) -> bool {
        let topic = self.topic;
        let committed =
            until_kafka_answers(topic, partition, "read the committed offset of", || {
                let reader = reader.clone();
                move || {
                    let mut asked = TopicPartitionList::new();
                    asked.add_partition(topic, partition);
                    reader
                        .committed_offsets(asked, KAFKA_ANSWERS_WITHIN)
                        .map(|answered| {
                            answered
                                .elements()
                                .iter()
                                .any(|element| matches!(element.offset(), Offset::Offset(_)))
                        })
                }
            })
            .await;
        if committed {
            return false;
        }
        let Some(next) = until_done(
            || self.left_by_the_release_before(partition),
            "read the offset that the release before stored of",
        )
        .await
        else {
            return false;
        };
        until_kafka_answers(topic, partition, "move to the stored offset of", || {
            let reader = reader.clone();
            move || reader.seek(topic, partition, Offset::Offset(next), KAFKA_ANSWERS_WITHIN)
        })
        .await;
        info!(
            topic,
            partition,
            offset = next,
            "The group had no offset of a partition, and reading starts at the offset that the release before stored"
        );
        true
    }

    async fn take(&self, reader: &Reader<H>, record: &OwnedMessage) {
        let (topic, group) = (self.topic, self.group);
        let (partition, offset) = (record.partition(), record.offset());
        self.is_at(partition, offset);
        let span = info_span!(
            "kafka consumer",
            otel.name = format!("{topic} process"),
            otel.kind = "consumer",
            messaging.system = "kafka",
            messaging.operation = "process",
            messaging.destination.name = topic,
            messaging.consumer.group.name = group,
            messaging.destination.partition.id = partition,
            messaging.kafka.offset = offset,
        );
        let _ = span.set_parent(global::get_text_map_propagator(|propagator| {
            propagator.extract(&Carried::of(record))
        }));
        let parked = self.handle_or_park(record).instrument(span).await;
        if parked {
            self.metrics.parked(group, topic, partition);
        }
        self.metrics.handled(group, topic, partition);
        if let Err(failure) = reader.store_offset(topic, partition, offset) {
            warn!(topic, partition, offset, error = %failure, "Could not keep the offset of a handled record, and the group may hand it again");
        }
        self.is_at(partition, offset + 1);
    }

    async fn handle_or_park(&self, record: &OwnedMessage) -> bool {
        let (partition, offset) = (record.partition(), record.offset());
        let value = Arc::new(record.payload().map(<[u8]>::to_vec));
        let mut wait = FIRST_RETRY;
        let mut tries = 0_u32;
        loop {
            tries = tries.saturating_add(1);
            let error = match self.asked(value.clone()).await {
                Ok(()) => return false,
                Err(Refused::Never(error)) => error,
                Err(Refused::Later) if tries.is_multiple_of(self.tries_before_parking) => {
                    format!("The handler asked {tries} times to get the record again later")
                }
                Err(Refused::Later) => {
                    sleep(wait).await;
                    wait = (wait * 2).min(LAST_RETRY);
                    continue;
                }
            };
            match self
                .park(partition, offset, value.as_deref(), &error, tries)
                .await
            {
                Ok(()) => {
                    warn!(
                        topic = self.topic,
                        partition,
                        offset,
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

    async fn asked(&self, value: Arc<Option<Vec<u8>>>) -> Result<(), Refused> {
        let handler = self.handler.clone();
        let mut handling = Handling(tokio::spawn(
            async move { handler.handle(value.as_deref()).await }.in_current_span(),
        ));
        match (&mut handling.0).await {
            Ok(answer) => answer,
            Err(failure) => {
                warn!(topic = self.topic, error = %failure, "The handler of a record stopped without an answer, and gets the record again");
                Err(Refused::Later)
            }
        }
    }
}

const NO_SUCH_TABLE: &str = "42P01";

struct Handling(JoinHandle<Result<(), Refused>>);

impl Drop for Handling {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn read_the_topic<H: Handler>(
    subscription: Subscription,
    database: Database,
    metrics: Metrics,
    handler: Arc<H>,
    partitions: Arc<Partitions>,
) {
    let topic = subscription.topic;
    let reader = loop {
        let reading = Reading {
            group: subscription.group,
            topic,
            tries_before_parking: subscription.tries_before_parking,
            database: database.clone(),
            metrics: metrics.clone(),
            handler: handler.clone(),
            partitions: partitions.clone(),
            runtime: Handle::current(),
            reader: OnceLock::new(),
            split: Mutex::default(),
        };
        match client(&subscription).create_with_context::<_, Reader<H>>(reading) {
            Ok(created) => break Arc::new(created),
            Err(failure) => {
                warn!(topic, error = %failure, "Could not make the Kafka client that reads a topic");
                sleep(LAST_RETRY).await;
            }
        }
    };
    let _ = reader.context().reader.set(Arc::downgrade(&reader));
    while let Err(failure) = reader.subscribe(&[topic]) {
        warn!(topic, error = %failure, "Could not ask the group for the partitions of a topic");
        sleep(FIRST_RETRY).await;
    }
    let mut errors = Errors::default();
    let mut followed = Instant::now();
    loop {
        metrics.loop_turned(subscription.group, topic, unix_seconds());
        if followed.elapsed() >= ASSIGNMENT_FOLLOWED_EVERY {
            follow_the_assignment(&reader);
            followed = Instant::now();
        }
        let outside = match timeout(ERRORS_TOLD_EVERY, reader.recv()).await {
            Err(_) => {
                errors.settled(topic);
                continue;
            }
            Ok(Ok(record)) => (record.partition(), record.offset()),
            Ok(Err(failure)) => {
                errors.tell(topic, &failure);
                yield_now().await;
                continue;
            }
        };
        let (partition, offset) = outside;
        warn!(
            topic,
            partition,
            offset,
            "A record came outside the queue of its partition, and the partition is read again from that record"
        );
        read_again_from(&reader, partition, offset);
    }
}

fn unix_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64())
}

fn follow_the_assignment<H: Handler>(reader: &Arc<Reader<H>>) {
    let reading = reader.context();
    match reader.assignment() {
        Ok(assigned) => reading.follow(&reading.of_the_topic(&assigned)),
        Err(failure) => {
            warn!(topic = reading.topic, error = %failure, "Could not read which partitions the group gives this member");
        }
    }
}

fn read_again_from<H: Handler>(reader: &Arc<Reader<H>>, partition: i32, offset: i64) {
    let reading = reader.context();
    let assigned = reader
        .assignment()
        .map(|assigned| reading.of_the_topic(&assigned).contains(&partition));
    match assigned {
        Ok(false) => {}
        Ok(true) => {
            if !reading.goes_back_to(partition, offset) {
                reading.start_reading(partition);
            }
        }
        Err(_) => {
            let waiting = reading.goes_back_to(partition, offset);
            if !waiting && reading.reads(partition) {
                reading.start_reading(partition);
            }
        }
    }
}

#[derive(Default)]
struct Errors {
    kinds: HashMap<String, Told>,
}

struct Told {
    at: Instant,
    untold: u64,
}

impl Errors {
    fn tell(&mut self, topic: &str, failure: &KafkaError) {
        let kind = failure.rdkafka_error_code().map_or_else(
            || {
                let named = format!("{failure:?}");
                named.split('(').next().unwrap_or_default().to_owned()
            },
            |code| format!("{code:?}"),
        );
        if let Some(told) = self.kinds.get_mut(&kind)
            && told.at.elapsed() < ERRORS_TOLD_EVERY
        {
            told.untold += 1;
            return;
        }
        let untold = self.kinds.get(&kind).map_or(0, |told| told.untold);
        warn!(topic, error = %failure, untold, "Kafka answered the reader of a topic with an error");
        self.kinds.insert(
            kind,
            Told {
                at: Instant::now(),
                untold: 0,
            },
        );
    }

    fn settled(&mut self, topic: &str) {
        for (kind, told) in self.kinds.drain() {
            if told.untold > 0 {
                warn!(
                    topic,
                    kind,
                    untold = told.untold,
                    "Kafka answered the reader of a topic with more errors of this kind, and has answered none for 10 seconds"
                );
            }
        }
    }
}

fn client(subscription: &Subscription) -> ClientConfig {
    let mut config = ClientConfig::new();
    config
        .set("bootstrap.servers", subscription.brokers.join(","))
        .set("group.id", subscription.group)
        .set("partition.assignment.strategy", "cooperative-sticky")
        .set("session.timeout.ms", MEMBER_MISSED_AFTER_MS)
        .set("enable.auto.commit", "true")
        .set("auto.commit.interval.ms", OFFSETS_COMMITTED_EVERY_MS)
        .set("enable.auto.offset.store", "false")
        .set("auto.offset.reset", "earliest")
        .set("topic.metadata.refresh.interval.ms", TOPIC_REFRESH_MS)
        .set("statistics.interval.ms", BEHIND_COUNTED_EVERY_MS)
        .set("fetch.wait.max.ms", FETCH_WAIT_MS)
        .set("queued.max.messages.kbytes", FETCH_KILOBYTES)
        .set_log_level(RDKafkaLogLevel::Warning);
    config
}

async fn read_partition<H: Handler>(
    reader: Arc<Reader<H>>,
    queue: StreamPartitionQueue<Reading<H>>,
    partition: i32,
) {
    let reading = reader.context().clone();
    if reading
        .starts_where_the_release_before_stopped(&reader, partition)
        .await
    {
        reading.goes_back_nowhere(partition);
    }
    let topic = reading.topic;
    while let Some(offset) = reading.going_back_to(partition) {
        until_kafka_answers(topic, partition, "go back to a record of", || {
            let reader = reader.clone();
            move || {
                reader.seek(
                    topic,
                    partition,
                    Offset::Offset(offset),
                    KAFKA_ANSWERS_WITHIN,
                )
            }
        })
        .await;
        if reading.went_back(partition, offset) {
            break;
        }
    }
    loop {
        let record = match timeout(QUEUE_ASKED_EVERY, queue.recv()).await {
            Err(_) => continue,
            Ok(Ok(record)) => record.detach(),
            Ok(Err(failure)) => {
                warn!(topic = reading.topic, partition, error = %failure, "Kafka answered the reader of a partition with an error");
                sleep(FIRST_RETRY).await;
                continue;
            }
        };
        reading.take(&reader, &record).await;
    }
}

async fn until_kafka_answers<T: Send + 'static, A: FnOnce() -> KafkaResult<T> + Send + 'static>(
    topic: &'static str,
    partition: i32,
    what: &'static str,
    ask: impl Fn() -> A,
) -> T {
    let mut wait = FIRST_RETRY;
    loop {
        match spawn_blocking(ask()).await {
            Ok(Ok(answer)) => return answer,
            Ok(Err(failure)) => {
                warn!(topic, partition, error = %failure, "Could not {what} a partition, and will try again");
            }
            Err(failure) => {
                warn!(topic, partition, error = %failure, "Could not {what} a partition, and will try again");
            }
        }
        sleep(wait).await;
        wait = (wait * 2).min(LAST_RETRY);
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

struct Carried<'a>(Vec<(&'a str, &'a [u8])>);

impl<'a> Carried<'a> {
    fn of(record: &'a OwnedMessage) -> Self {
        Self(
            record
                .headers()
                .map(|headers| {
                    headers
                        .iter()
                        .filter_map(|header| header.value.map(|value| (header.key, value)))
                        .collect()
                })
                .unwrap_or_default(),
        )
    }
}

impl Extractor for Carried<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(carried, _)| *carried == key)
            .and_then(|(_, value)| std::str::from_utf8(value).ok())
    }

    fn keys(&self) -> Vec<&str> {
        self.0.iter().map(|(key, _)| *key).collect()
    }
}
