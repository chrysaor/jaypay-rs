use std::time::Duration;

use rskafka::client::{
    ClientBuilder,
    partition::{OffsetAt, UnknownTopicHandling},
};

pub async fn create_topic(broker: &str, topic: &str, partitions: i32) {
    let client = ClientBuilder::new(vec![broker.to_owned()])
        .build()
        .await
        .unwrap();
    client
        .controller_client()
        .unwrap()
        .create_topic(topic, partitions, 1, 5_000)
        .await
        .unwrap();
    let every_partition_answers = async {
        for partition in 0..partitions {
            client
                .partition_client(topic, partition, UnknownTopicHandling::Retry)
                .await
                .unwrap()
                .get_offset(OffsetAt::Latest)
                .await
                .unwrap();
        }
    };
    tokio::time::timeout(Duration::from_secs(60), every_partition_answers)
        .await
        .unwrap_or_else(|_| panic!("Kafka did not have {topic} ready within 60 seconds"));
}
