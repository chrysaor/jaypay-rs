mod support;

use jaypay_common::instant::text_in_millis;
use jaypay_common::metrics::Metrics;
use money_service::adapter::recharge::{TOPIC, WALLET_RECHARGED, WalletRecharged, WalletRecharges};
use outlast::outbox::{Message, Transport};
use std::time::Duration;
use support::{Kafka, MoneyQuery, Postgres, member};
use time::OffsetDateTime;
use tokio::time::timeout;
use uuid::Uuid;

const KAFKA_ANSWERS_WITHIN: Duration = Duration::from_secs(30);

fn credited(member: &str, amount: i64) -> Message {
    let recharged = WalletRecharged {
        recharging_request_id: Uuid::new_v4().to_string(),
        membership_id: member.to_owned(),
        amount,
        recharged_at: text_in_millis(OffsetDateTime::now_utc()),
        message_id: None,
    };
    Message {
        id: Uuid::new_v4(),
        key: format!("{WALLET_RECHARGED}:{member}"),
        kind: WALLET_RECHARGED.to_owned(),
        payload: serde_json::to_value(recharged).unwrap(),
        attempt: 1,
    }
}

fn sent_again(first: &Message) -> Message {
    let mut recharged: WalletRecharged = first.payload().unwrap();
    recharged.message_id = Some(first.id.to_string());
    Message {
        id: Uuid::new_v4(),
        payload: serde_json::to_value(recharged).unwrap(),
        ..first.clone()
    }
}

async fn send(money: &WalletRecharges, message: &Message) {
    timeout(KAFKA_ANSWERS_WITHIN, money.send(message))
        .await
        .unwrap()
        .unwrap();
}

async fn read_through(kafka: &Kafka, records: i64) {
    support::group::read_through(&kafka.broker, money_query_service::GROUP, TOPIC, records).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn counts_what_money_service_sends_once_and_once_more_after_reading_the_topic_again_from_the_start()
 {
    assert_eq!(money_query_service::adapter::kafka::TOPIC, TOPIC);
    let (kafka, postgres) = tokio::join!(Kafka::start(), Postgres::start());
    let query = MoneyQuery::start_on(postgres).await;
    kafka.topic(TOPIC, 3).await;
    let money = WalletRecharges::new(&kafka.broker, &Metrics::default());
    let (seocho, mapo) = (member(), member());
    let repeated = credited(&seocho, 3000);
    for message in [
        &repeated,
        &credited(&seocho, 500),
        &repeated,
        &credited(&mapo, 700),
    ] {
        send(&money, message).await;
    }

    let consumer = money_query_service::consume_wallet_recharges(
        &kafka.broker,
        query.database.clone(),
        &Metrics::default(),
        query.totals.clone(),
    );
    read_through(&kafka, 4).await;
    let first = (query.total_of(&seocho).await, query.total_of(&mapo).await);
    consumer.stop();
    let read = support::group::committed(&kafka.broker, money_query_service::GROUP, TOPIC).await;
    support::group::forgets(&kafka.broker, money_query_service::GROUP).await;
    send(&money, &credited(&mapo, 50)).await;
    for (partition, next) in read {
        sqlx::query("INSERT INTO kafka_consumer_offset VALUES ($1, $2, $3, $4)")
            .bind(money_query_service::GROUP)
            .bind(TOPIC)
            .bind(partition)
            .bind(next + 1)
            .execute(query.database.pool())
            .await
            .unwrap();
    }

    let again = money_query_service::consume_wallet_recharges(
        &kafka.broker,
        query.database.clone(),
        &Metrics::default(),
        query.totals.clone(),
    );
    read_through(&kafka, 5).await;
    again.stop();

    assert_eq!(first, (3500, 700));
    assert_eq!(query.total_of(&seocho).await, 3500);
    assert_eq!(query.total_of(&mapo).await, 750);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_sent_again_as_a_new_message_is_counted_once_whether_or_not_its_first_copy_was_counted()
 {
    let (kafka, postgres) = tokio::join!(Kafka::start(), Postgres::start());
    let query = MoneyQuery::start_on(postgres).await;
    kafka.topic(TOPIC, 3).await;
    let money = WalletRecharges::new(&kafka.broker, &Metrics::default());
    let (counted, never_sent) = (member(), member());
    let first = credited(&counted, 3000);
    let lost = credited(&never_sent, 700);
    for message in [
        &first,
        &credited(&counted, 500),
        &sent_again(&first),
        &sent_again(&lost),
    ] {
        send(&money, message).await;
    }

    let consumer = money_query_service::consume_wallet_recharges(
        &kafka.broker,
        query.database.clone(),
        &Metrics::default(),
        query.totals.clone(),
    );
    read_through(&kafka, 4).await;
    consumer.stop();

    assert_ne!(sent_again(&first).id, first.id);
    assert_eq!(query.total_of(&counted).await, 3500);
    assert_eq!(query.total_of(&never_sent).await, 700);
}
