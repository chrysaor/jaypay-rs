mod support;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use jaypay_common::metrics::Metrics;
use jaypay_common::{
    consumer::{Consumer, Handler, Retry, Subscription},
    database::Database,
};
use support::{create_topic, eventually, kafka, postgres, produce};
use tokio::time::sleep;

const GROUP: &str = "test-group";
const TOPIC: &str = "test.events";

#[derive(Clone, Default)]
struct Collected {
    values: Arc<Mutex<Vec<String>>>,
    failures: Arc<Mutex<HashMap<String, u32>>>,
    panics: Arc<Mutex<HashMap<String, u32>>>,
    attempts: Arc<Mutex<HashMap<String, u32>>>,
}

impl Collected {
    fn failing(self, value: &str, times: u32) -> Self {
        self.failures
            .lock()
            .unwrap()
            .insert(value.to_owned(), times);
        self
    }

    fn panicking(self, value: &str, times: u32) -> Self {
        self.panics.lock().unwrap().insert(value.to_owned(), times);
        self
    }

    fn values(&self) -> Vec<String> {
        self.values.lock().unwrap().clone()
    }

    fn of(&self, prefix: &str) -> Vec<String> {
        self.values()
            .into_iter()
            .filter(|value| value.starts_with(prefix))
            .collect()
    }

    fn attempts(&self, value: &str) -> u32 {
        self.attempts
            .lock()
            .unwrap()
            .get(value)
            .copied()
            .unwrap_or_default()
    }
}

impl Handler for Collected {
    async fn handle(&self, value: Option<&[u8]>) -> Result<(), Retry> {
        let value = String::from_utf8(value.unwrap_or_default().to_vec()).unwrap();
        *self
            .attempts
            .lock()
            .unwrap()
            .entry(value.clone())
            .or_default() += 1;
        let panics = self
            .panics
            .lock()
            .unwrap()
            .get_mut(&value)
            .filter(|left| **left > 0)
            .map(|left| *left -= 1)
            .is_some();
        assert!(!panics, "the handler broke on {value}");
        if let Some(left) = self.failures.lock().unwrap().get_mut(&value)
            && *left > 0
        {
            *left -= 1;
            return Err(Retry);
        }
        self.values.lock().unwrap().push(value);
        Ok(())
    }
}

fn start(broker: &str, database: &Database, collected: &Collected) -> Consumer {
    counted(broker, database, &Metrics::default(), collected)
}

fn counted(
    broker: &str,
    database: &Database,
    metrics: &Metrics,
    collected: &Collected,
) -> Consumer {
    Consumer::start(
        Subscription::new(GROUP, TOPIC, broker),
        database.clone(),
        metrics,
        collected.clone(),
    )
}

async fn stored(database: &Database) -> Vec<(i32, i64)> {
    sqlx::query_as(
        "SELECT kafka_partition, next_offset FROM kafka_consumer_offset \
         WHERE consumer_group = $1 AND topic = $2 ORDER BY kafka_partition",
    )
    .bind(GROUP)
    .bind(TOPIC)
    .fetch_all(database.pool())
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_every_partition_from_its_earliest_record_and_a_new_consumer_goes_on_after_the_stored_offsets()
 {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 3).await;
    produce(&broker, TOPIC, 0, &["a0", "a1"]).await;
    produce(&broker, TOPIC, 1, &["b0"]).await;
    produce(&broker, TOPIC, 2, &["c0", "c1", "c2"]).await;
    let first = Collected::default();

    let consumer = start(&broker, &database, &first);
    eventually("the first consumer read six records", || {
        first.values().len() == 6
    })
    .await;
    for _ in 0..100 {
        if stored(&database).await == [(0, 2), (1, 1), (2, 3)] {
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    consumer.stop();
    produce(&broker, TOPIC, 0, &["a2"]).await;
    produce(&broker, TOPIC, 2, &["c3"]).await;
    let second = Collected::default();
    let consumer = start(&broker, &database, &second);
    eventually("the second consumer read two records", || {
        second.values().len() == 2
    })
    .await;
    sleep(Duration::from_secs(2)).await;
    consumer.stop();

    assert_eq!(first.of("a"), ["a0", "a1"]);
    assert_eq!(first.of("b"), ["b0"]);
    assert_eq!(first.of("c"), ["c0", "c1", "c2"]);
    let mut after = second.values();
    after.sort();
    assert_eq!(after, ["a2", "c3"]);
    assert_eq!(stored(&database).await, [(0, 3), (1, 1), (2, 4)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn hands_a_record_again_until_its_handler_takes_it_and_keeps_the_order_of_the_partition() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["a0", "a1"]).await;
    let collected = Collected::default().failing("a0", 2);

    let consumer = start(&broker, &database, &collected);
    eventually("the consumer read both records", || {
        collected.values().len() == 2
    })
    .await;
    consumer.stop();

    assert_eq!(collected.values(), ["a0", "a1"]);
    assert_eq!(collected.attempts("a0"), 3);
    assert_eq!(collected.attempts("a1"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_a_partition_again_from_its_stored_offset_after_its_handler_panicked() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["a0", "a1"]).await;
    let collected = Collected::default().panicking("a0", 1);

    let consumer = start(&broker, &database, &collected);
    eventually("the consumer read both records", || {
        collected.values().len() == 2
    })
    .await;
    consumer.stop();

    assert_eq!(collected.values(), ["a0", "a1"]);
    assert_eq!(collected.attempts("a0"), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_a_topic_that_appears_after_it_started() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    let collected = Collected::default();

    let consumer = start(&broker, &database, &collected);
    sleep(Duration::from_secs(1)).await;
    create_topic(&broker, TOPIC, 2).await;
    produce(&broker, TOPIC, 1, &["late"]).await;
    eventually("the consumer read the late record", || {
        collected.values().len() == 1
    })
    .await;
    consumer.stop();

    assert_eq!(collected.values(), ["late"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn starts_again_at_the_earliest_record_when_kafka_no_longer_holds_the_stored_offset() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["a0", "a1"]).await;
    sqlx::query(
        "INSERT INTO kafka_consumer_offset (consumer_group, topic, kafka_partition, next_offset) \
         VALUES ($1, $2, 0, 1000)",
    )
    .bind(GROUP)
    .bind(TOPIC)
    .execute(database.pool())
    .await
    .unwrap();
    let collected = Collected::default();

    let consumer = start(&broker, &database, &collected);
    eventually("the consumer read both records", || {
        collected.values().len() == 2
    })
    .await;
    for _ in 0..100 {
        if stored(&database).await == [(0, 2)] {
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    consumer.stop();

    assert_eq!(collected.values(), ["a0", "a1"]);
    assert_eq!(stored(&database).await, [(0, 2)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn counts_the_records_it_handled_and_the_records_it_is_behind_for_each_partition() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 2).await;
    produce(&broker, TOPIC, 0, &["a0", "stuck", "a2"]).await;
    produce(&broker, TOPIC, 1, &["b0"]).await;
    let collected = Collected::default().failing("stuck", 4);
    let metrics = Metrics::default();
    let of = |name: &str, partition: i32, value: i64| {
        format!("{name}{{group=\"{GROUP}\",topic=\"{TOPIC}\",partition=\"{partition}\"}} {value}\n")
    };

    let consumer = counted(&broker, &database, &metrics, &collected);

    eventually("one record of partition 0 is handled and two wait", || {
        let text = metrics.encode();
        text.contains(&of("kafka_consumer_records_handled_total", 0, 1))
            && text.contains(&of("kafka_consumer_records_behind", 0, 2))
    })
    .await;
    eventually("every record is handled and none waits", || {
        let text = metrics.encode();
        text.contains(&of("kafka_consumer_records_handled_total", 0, 3))
            && text.contains(&of("kafka_consumer_records_behind", 0, 0))
            && text.contains(&of("kafka_consumer_records_handled_total", 1, 1))
            && text.contains(&of("kafka_consumer_records_behind", 1, 0))
    })
    .await;
    consumer.stop();
    assert_eq!(collected.attempts("stuck"), 5);
}
