use std::time::Duration;

use rdkafka::{
    ClientConfig, Offset, TopicPartitionList,
    admin::{AdminClient, AdminOptions},
    client::DefaultClientContext,
    consumer::{BaseConsumer, Consumer as _},
};

#[allow(dead_code)]
pub async fn committed(broker: &str, group: &str, topic: &str) -> Vec<(i32, i64)> {
    let (broker, group, topic) = (broker.to_owned(), group.to_owned(), topic.to_owned());
    tokio::task::spawn_blocking(move || {
        let asking: BaseConsumer = ClientConfig::new()
            .set("bootstrap.servers", broker)
            .set("group.id", group)
            .create()
            .unwrap();
        let Ok(known) = asking.fetch_metadata(Some(&topic), Duration::from_secs(10)) else {
            return Vec::new();
        };
        let mut asked = TopicPartitionList::new();
        for found in known.topics().iter().filter(|found| found.name() == topic) {
            for partition in found.partitions() {
                asked.add_partition(&topic, partition.id());
            }
        }
        let mut answered: Vec<(i32, i64)> = asking
            .committed_offsets(asked, Duration::from_secs(10))
            .map(|answered| {
                answered
                    .elements()
                    .iter()
                    .filter_map(|element| match element.offset() {
                        Offset::Offset(next) => Some((element.partition(), next)),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        answered.sort_unstable();
        answered
    })
    .await
    .unwrap()
}

#[allow(dead_code)]
pub async fn commits(broker: &str, group: &str, topic: &str, expected: &[(i32, i64)]) {
    let mut found = Vec::new();
    for _ in 0..300 {
        found = committed(broker, group, topic).await;
        if found == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("The group committed {found:?} and not {expected:?}");
}

#[allow(dead_code)]
pub async fn read_through(broker: &str, group: &str, topic: &str, records: i64) {
    let mut read = 0;
    for _ in 0..1200 {
        read = committed(broker, group, topic)
            .await
            .iter()
            .map(|(_, next)| next)
            .sum();
        if read == records {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("The group {group} read {read} records and not {records} within 120 seconds");
}

#[allow(dead_code)]
pub async fn forgets(broker: &str, group: &str) {
    let admin: AdminClient<DefaultClientContext> = ClientConfig::new()
        .set("bootstrap.servers", broker)
        .create()
        .unwrap();
    let mut answered = String::new();
    for _ in 0..300 {
        match admin.delete_groups(&[group], &AdminOptions::new()).await {
            Ok(results) if results.iter().all(Result::is_ok) => return,
            other => answered = format!("{other:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("Kafka did not delete the group {group}: {answered}");
}
