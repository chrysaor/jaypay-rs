mod support;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use jaypay_common::metrics::Metrics;
use jaypay_common::{
    consumer::{Consumer, Handler, Refused, Subscription},
    database::Database,
};
use support::{
    commit, commits, committed, create_topic, eventually, forgets, kafka, postgres, produce,
    remove_before,
};
use tokio::time::sleep;

const GROUP: &str = "test-group";
const TOPIC: &str = "test.events";

#[derive(Clone, Default)]
struct Collected {
    values: Arc<Mutex<Vec<String>>>,
    failures: Arc<Mutex<HashMap<String, u32>>>,
    panics: Arc<Mutex<HashMap<String, u32>>>,
    never: Arc<Mutex<Vec<String>>>,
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

    fn never_taking(self, value: &str) -> Self {
        self.never.lock().unwrap().push(value.to_owned());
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
    async fn handle(&self, value: Option<&[u8]>) -> Result<(), Refused> {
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
        if self.never.lock().unwrap().contains(&value) {
            return Err(Refused::Never(format!(
                "{value} is not a record of this handler"
            )));
        }
        if let Some(left) = self.failures.lock().unwrap().get_mut(&value)
            && *left > 0
        {
            *left -= 1;
            return Err(Refused::Later);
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

type ParkedRow = (i32, i64, Option<Vec<u8>>, String, i32);

async fn parked(database: &Database) -> Vec<ParkedRow> {
    sqlx::query_as(
        "SELECT kafka_partition, kafka_offset, record_value, error, tries FROM kafka_parked_record \
         WHERE consumer_group = $1 AND topic = $2 AND ended_at IS NULL ORDER BY kafka_partition, kafka_offset",
    )
    .bind(GROUP)
    .bind(TOPIC)
    .fetch_all(database.pool())
    .await
    .unwrap()
}

fn told_of_removed_records(metrics: &Metrics) -> Option<u64> {
    let series = format!(
        "kafka_consumer_starts_after_removed_records_total{{group=\"{GROUP}\",topic=\"{TOPIC}\",partition=\"0\"}} "
    );
    metrics
        .encode()
        .lines()
        .find_map(|line| line.strip_prefix(&series)?.parse().ok())
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_every_partition_from_its_earliest_record_and_a_new_consumer_goes_on_after_the_offsets_of_the_group()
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
    commits(&broker, GROUP, TOPIC, &[(0, 2), (1, 1), (2, 3)]).await;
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
    commits(&broker, GROUP, TOPIC, &[(0, 3), (1, 1), (2, 4)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_a_whole_partition_again_when_the_group_lost_its_offset_and_tells_of_no_removed_record()
 {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["a0", "a1"]).await;
    let first = Collected::default();
    let consumer = start(&broker, &database, &first);
    commits(&broker, GROUP, TOPIC, &[(0, 2)]).await;
    consumer.stop();
    forgets(&broker, GROUP).await;
    let (again, metrics) = (Collected::default(), Metrics::default());

    let consumer = counted(&broker, &database, &metrics, &again);
    commits(&broker, GROUP, TOPIC, &[(0, 2)]).await;
    consumer.stop();

    assert_eq!(first.values(), ["a0", "a1"]);
    assert_eq!(again.values(), ["a0", "a1"]);
    assert_eq!(told_of_removed_records(&metrics), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn tells_that_kafka_removed_records_before_a_group_without_an_offset_started() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["a0", "a1", "a2", "a3"]).await;
    remove_before(&broker, TOPIC, 0, 2).await;
    let (collected, metrics) = (Collected::default(), Metrics::default());

    let consumer = counted(&broker, &database, &metrics, &collected);
    commits(&broker, GROUP, TOPIC, &[(0, 4)]).await;
    consumer.stop();

    assert_eq!(collected.values(), ["a2", "a3"]);
    assert_eq!(told_of_removed_records(&metrics), Some(1));
}

#[tokio::test(flavor = "multi_thread")]
async fn tells_that_kafka_removed_records_the_group_had_not_read_yet() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["a0"]).await;
    let first = Collected::default();
    let consumer = start(&broker, &database, &first);
    commits(&broker, GROUP, TOPIC, &[(0, 1)]).await;
    consumer.stop();
    produce(&broker, TOPIC, 0, &["a1", "a2", "a3"]).await;
    remove_before(&broker, TOPIC, 0, 3).await;
    let (second, metrics) = (Collected::default(), Metrics::default());

    let consumer = counted(&broker, &database, &metrics, &second);
    commits(&broker, GROUP, TOPIC, &[(0, 4)]).await;
    consumer.stop();

    assert_eq!(first.values(), ["a0"]);
    assert_eq!(second.values(), ["a3"]);
    assert_eq!(told_of_removed_records(&metrics), Some(1));
}

#[tokio::test(flavor = "multi_thread")]
async fn tells_nothing_when_kafka_removed_only_records_the_group_had_read() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["a0", "a1"]).await;
    let first = Collected::default();
    let consumer = start(&broker, &database, &first);
    commits(&broker, GROUP, TOPIC, &[(0, 2)]).await;
    consumer.stop();
    remove_before(&broker, TOPIC, 0, 2).await;
    produce(&broker, TOPIC, 0, &["a2"]).await;
    let (second, metrics) = (Collected::default(), Metrics::default());

    let consumer = counted(&broker, &database, &metrics, &second);
    commits(&broker, GROUP, TOPIC, &[(0, 3)]).await;
    consumer.stop();

    assert_eq!(second.values(), ["a2"]);
    assert_eq!(told_of_removed_records(&metrics), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn tells_of_a_partition_without_a_record_left_and_the_group_keeps_no_offset_it_did_not_read()
{
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["a0", "a1"]).await;
    remove_before(&broker, TOPIC, 0, 2).await;
    let (collected, metrics) = (Collected::default(), Metrics::default());

    let consumer = counted(&broker, &database, &metrics, &collected);
    eventually("the reader told of the removed records", || {
        told_of_removed_records(&metrics) == Some(1)
    })
    .await;
    sleep(Duration::from_secs(2)).await;
    let before_a_record = committed(&broker, GROUP, TOPIC).await;
    produce(&broker, TOPIC, 0, &["a2"]).await;
    commits(&broker, GROUP, TOPIC, &[(0, 3)]).await;
    consumer.stop();

    assert_eq!(before_a_record, []);
    assert_eq!(collected.values(), ["a2"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn starts_again_at_the_earliest_record_when_the_offset_of_the_group_is_past_the_end() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["a0", "a1", "a2"]).await;
    remove_before(&broker, TOPIC, 0, 1).await;
    commit(&broker, GROUP, TOPIC, 0, 1000).await;
    let (collected, metrics) = (Collected::default(), Metrics::default());

    let consumer = counted(&broker, &database, &metrics, &collected);
    commits(&broker, GROUP, TOPIC, &[(0, 3)]).await;
    consumer.stop();

    assert_eq!(collected.values(), ["a1", "a2"]);
    assert_eq!(told_of_removed_records(&metrics), Some(1));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_consumers_of_one_group_share_the_partitions_and_one_reads_them_all_after_the_other_stopped()
 {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 2).await;
    let (one, other) = (Collected::default(), Collected::default());
    let first = start(&broker, &database, &one);
    let second = start(&broker, &database, &other);
    let mut sent = Vec::new();
    for round in 0..300 {
        if !one.values().is_empty() && !other.values().is_empty() {
            break;
        }
        let (even, odd) = (format!("a{round}"), format!("b{round}"));
        produce(&broker, TOPIC, 0, &[&even]).await;
        produce(&broker, TOPIC, 1, &[&odd]).await;
        sent.extend([even, odd]);
        sleep(Duration::from_millis(200)).await;
    }
    eventually("the two consumers read every record", || {
        let read = [one.values(), other.values()].concat();
        sent.iter().all(|value| read.contains(value))
    })
    .await;
    let last_of = |collected: &Collected| {
        collected
            .values()
            .last()
            .and_then(|value| value.chars().next())
    };
    let shared = (last_of(&one), last_of(&other));

    first.stop();
    produce(&broker, TOPIC, 0, &["a-last"]).await;
    produce(&broker, TOPIC, 1, &["b-last"]).await;
    eventually("the consumer that stays reads both partitions", || {
        let read = other.values();
        read.contains(&"a-last".to_owned()) && read.contains(&"b-last".to_owned())
    })
    .await;
    second.stop();

    assert!(shared.0.is_some() && shared.1.is_some());
    assert_ne!(shared.0, shared.1);
    assert!(!one.values().contains(&"a-last".to_owned()));
    assert!(!one.values().contains(&"b-last".to_owned()));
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
async fn hands_a_record_again_after_its_handler_panicked() {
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
async fn reads_again_after_kafka_restarted_and_loaded_the_group_again() {
    let (kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    let collected = Collected::default();
    create_topic(&broker, TOPIC, 1).await;
    let consumer = start(&broker, &database, &collected);
    produce(&broker, TOPIC, 0, &["before"]).await;
    eventually("the consumer read the record before the restart", || {
        collected.values().len() == 1
    })
    .await;

    for down in [2, 12] {
        kafka.stop_with_timeout(Some(0)).await.unwrap();
        sleep(Duration::from_secs(down)).await;
        kafka.start().await.unwrap();
        sleep(Duration::from_secs(5)).await;
    }
    produce(&broker, TOPIC, 0, &["after"]).await;
    let control = Collected::default();
    let fresh = Consumer::start(
        Subscription::new("control-group", TOPIC, &broker),
        database.clone(),
        &Metrics::default(),
        control.clone(),
    );
    eventually("another group read the record after the restarts", || {
        control.values().iter().any(|value| value == "after")
    })
    .await;
    fresh.stop();
    eventually("the consumer read the record after the restarts", || {
        collected.values().iter().any(|value| value == "after")
    })
    .await;
    consumer.stop();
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

#[tokio::test(flavor = "multi_thread")]
async fn counts_the_partitions_each_member_reads_as_the_group_shares_them() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 2).await;
    let first_metrics = Metrics::default();
    let second_metrics = Metrics::default();
    let reads = |metrics: &Metrics, partitions: i64| {
        metrics.encode().contains(&format!(
            "kafka_consumer_partitions_read{{group=\"{GROUP}\",topic=\"{TOPIC}\"}} {partitions}\n"
        ))
    };

    let first = counted(&broker, &database, &first_metrics, &Collected::default());
    eventually("the only member reads both partitions", || {
        reads(&first_metrics, 2)
    })
    .await;
    let second = counted(&broker, &database, &second_metrics, &Collected::default());
    eventually("each member reads one partition", || {
        reads(&first_metrics, 1) && reads(&second_metrics, 1)
    })
    .await;
    second.stop();
    eventually("the member left reads both partitions again", || {
        reads(&first_metrics, 2)
    })
    .await;
    first.stop();
    assert!(reads(&first_metrics, 0));
}

fn loop_turned_at(metrics: &Metrics) -> Option<f64> {
    let prefix =
        format!("kafka_consumer_loop_turned_seconds{{group=\"{GROUP}\",topic=\"{TOPIC}\"}} ");
    metrics
        .encode()
        .lines()
        .find_map(|line| line.strip_prefix(&prefix).map(str::to_owned))
        .and_then(|value| value.parse().ok())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_loop_of_a_reader_keeps_turning_while_kafka_cannot_be_reached() {
    let (kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    let metrics = Metrics::default();
    let collected = Collected::default();
    let consumer = counted(&broker, &database, &metrics, &collected);
    produce(&broker, TOPIC, 0, &["before"]).await;
    eventually(
        "the consumer read the record before Kafka went away",
        || collected.values().len() == 1,
    )
    .await;

    kafka.stop_with_timeout(Some(0)).await.unwrap();
    let away = loop_turned_at(&metrics).expect("the loop serves the time of its last turn");
    sleep(Duration::from_secs(25)).await;
    let later = loop_turned_at(&metrics).expect("the loop serves the time of its last turn");
    assert!(
        later - away >= 10.0,
        "the loop turned at {away} and then at {later} while Kafka was away"
    );
    kafka.start().await.unwrap();
    produce(&broker, TOPIC, 0, &["after"]).await;
    eventually("the consumer read the record after Kafka came back", || {
        collected.values().iter().any(|value| value == "after")
    })
    .await;
    consumer.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn two_members_read_every_partition_again_after_kafka_was_away_longer_than_a_session() {
    let (kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 2).await;
    let first_metrics = Metrics::default();
    let second_metrics = Metrics::default();
    let read_by = |metrics: &Metrics| {
        let prefix =
            format!("kafka_consumer_partitions_read{{group=\"{GROUP}\",topic=\"{TOPIC}\"}} ");
        metrics
            .encode()
            .lines()
            .find_map(|line| line.strip_prefix(&prefix).map(str::to_owned))
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0)
    };
    let collected = Collected::default();
    let first = counted(&broker, &database, &first_metrics, &collected);
    let second = counted(&broker, &database, &second_metrics, &collected);
    eventually("each member reads one partition", || {
        read_by(&first_metrics) == 1 && read_by(&second_metrics) == 1
    })
    .await;

    kafka.stop_with_timeout(Some(0)).await.unwrap();
    sleep(Duration::from_secs(15)).await;
    kafka.start().await.unwrap();
    produce(&broker, TOPIC, 0, &["zero"]).await;
    produce(&broker, TOPIC, 1, &["one"]).await;
    eventually(
        "the members read a record of each partition after Kafka came back",
        || {
            let values = collected.values();
            values.iter().any(|value| value == "zero") && values.iter().any(|value| value == "one")
        },
    )
    .await;
    eventually("the members read both partitions between them", || {
        read_by(&first_metrics) + read_by(&second_metrics) == 2
    })
    .await;
    second.stop();
    first.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_got_no_partition_counts_none() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    let first_metrics = Metrics::default();
    let second_metrics = Metrics::default();
    let reads = |metrics: &Metrics, partitions: i64| {
        metrics.encode().contains(&format!(
            "kafka_consumer_partitions_read{{group=\"{GROUP}\",topic=\"{TOPIC}\"}} {partitions}\n"
        ))
    };

    let first = counted(&broker, &database, &first_metrics, &Collected::default());
    eventually("the first member reads the partition", || {
        reads(&first_metrics, 1)
    })
    .await;
    let second = counted(&broker, &database, &second_metrics, &Collected::default());
    eventually("the second member counts no partition", || {
        reads(&second_metrics, 0)
    })
    .await;
    second.stop();
    first.stop();

    assert!(reads(&first_metrics, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_of_a_topic_that_does_not_exist_counts_nothing() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    let metrics = Metrics::default();

    let consumer = counted(&broker, &database, &metrics, &Collected::default());
    sleep(Duration::from_secs(15)).await;
    assert!(!metrics.encode().contains("kafka_consumer_partitions_read{"));
    consumer.stop();

    assert!(!metrics.encode().contains("kafka_consumer_partitions_read{"));
}

#[tokio::test(flavor = "multi_thread")]
async fn parks_at_once_a_record_its_handler_never_takes_and_goes_on_to_the_next() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["a0", "broken", "a2"]).await;
    let collected = Collected::default().never_taking("broken");
    let metrics = Metrics::default();

    let consumer = counted(&broker, &database, &metrics, &collected);
    eventually(
        "the consumer read the records around the broken one",
        || collected.values().len() == 2,
    )
    .await;
    eventually("the offset is behind the last record", || {
        metrics.encode().contains(&format!(
            "kafka_consumer_records_handled_total{{group=\"{GROUP}\",topic=\"{TOPIC}\",partition=\"0\"}} 3\n"
        ))
    })
    .await;
    consumer.stop();

    assert_eq!(collected.values(), ["a0", "a2"]);
    assert_eq!(collected.attempts("broken"), 1);
    assert_eq!(
        parked(&database).await,
        [(
            0,
            1,
            Some(b"broken".to_vec()),
            "broken is not a record of this handler".to_owned(),
            1
        )]
    );
    assert!(metrics.encode().contains(&format!(
        "kafka_consumer_records_parked_total{{group=\"{GROUP}\",topic=\"{TOPIC}\",partition=\"0\"}} 1\n"
    )));
}

#[tokio::test(flavor = "multi_thread")]
async fn parks_a_record_after_its_handler_asked_for_it_again_the_given_number_of_times() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["stuck", "a1"]).await;
    let collected = Collected::default().failing("stuck", u32::MAX);

    let consumer = Consumer::start(
        Subscription::new(GROUP, TOPIC, &broker).parking_after(3),
        database.clone(),
        &Metrics::default(),
        collected.clone(),
    );
    eventually("the consumer read the record behind the stuck one", || {
        collected.values() == ["a1"]
    })
    .await;
    consumer.stop();

    assert_eq!(collected.attempts("stuck"), 3);
    let rows = parked(&database).await;
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].0, rows[0].1, rows[0].4), (0, 0, 3));
    assert_eq!(
        rows[0].3,
        "The handler asked 3 times to get the record again later"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parked_record_moves_the_offset_of_the_group_past_it() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["broken"]).await;
    let collected = Collected::default().never_taking("broken");

    let consumer = start(&broker, &database, &collected);
    commits(&broker, GROUP, TOPIC, &[(0, 1)]).await;
    consumer.stop();

    assert_eq!(collected.attempts("broken"), 1);
    assert_eq!(parked(&database).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_that_was_parked_before_the_offset_moved_is_parked_once() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["broken", "a1"]).await;
    sqlx::query(
        "INSERT INTO kafka_parked_record (consumer_group, topic, kafka_partition, kafka_offset, record_value, error, tries) \
         VALUES ($1, $2, 0, 0, 'broken', 'parked by a process that stopped', 1)",
    )
    .bind(GROUP)
    .bind(TOPIC)
    .execute(database.pool())
    .await
    .unwrap();
    let collected = Collected::default().never_taking("broken");

    let consumer = start(&broker, &database, &collected);
    eventually("the consumer read the record behind the parked one", || {
        collected.values() == ["a1"]
    })
    .await;
    consumer.stop();

    let rows = parked(&database).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].3, "parked by a process that stopped");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_stays_with_its_handler_while_the_parking_table_cannot_be_written() {
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, TOPIC, 1).await;
    produce(&broker, TOPIC, 0, &["broken", "a1"]).await;
    sqlx::query("ALTER TABLE kafka_parked_record RENAME TO kafka_parked_record_away")
        .execute(database.pool())
        .await
        .unwrap();
    let collected = Collected::default().never_taking("broken");

    let consumer = start(&broker, &database, &collected);
    eventually("the record is handed to its handler a second time", || {
        collected.attempts("broken") >= 2
    })
    .await;
    assert_eq!(collected.values(), Vec::<String>::new());
    assert_eq!(committed(&broker, GROUP, TOPIC).await, []);
    sqlx::query("ALTER TABLE kafka_parked_record_away RENAME TO kafka_parked_record")
        .execute(database.pool())
        .await
        .unwrap();
    eventually("the consumer read the record behind the parked one", || {
        collected.values() == ["a1"]
    })
    .await;
    consumer.stop();

    assert_eq!(parked(&database).await.len(), 1);
}
