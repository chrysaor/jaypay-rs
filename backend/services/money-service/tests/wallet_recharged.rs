mod support;

use jaypay_common::metrics::Metrics;
use std::{sync::Arc, time::Duration};

use durably_outbox::{BoxError, Dispatcher, DispatcherConfig, Message, Outcome, Transport};
use money_service::adapter::recharge::{TOPIC, WalletRecharges};
use serde_json::Value;
use support::{
    Money, TEST_TIMEOUT,
    banking::Banking,
    change_body,
    kafka::{kafka, one_partition_topic, records},
    new_request_id,
};
use tokio::{sync::Notify, time::timeout};
use uuid::Uuid;

const KAFKA_ANSWERS_WITHIN: Duration = Duration::from_secs(30);

struct Credited {
    money: Money,
    member: String,
    id: String,
}

async fn credited() -> Credited {
    let banking = Banking::default();
    let money = Money::start_recharging(&banking, TEST_TIMEOUT).await;
    let process = money.process().await;
    let member = money.member_with_balance(0).await;
    let id = new_request_id();
    let (status, body) = money
        .post_json("/money/increase-eda", &change_body(&id, &member, "700"))
        .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    money.settle(&process).await;
    assert_eq!(money.balance_of(&member).await, 700);
    money.new_steps_are_due().await;
    Credited { money, member, id }
}

async fn waiting(money: &Money) -> Vec<Uuid> {
    sqlx::query_scalar("SELECT message_id FROM durably_outbox WHERE kind = 'wallet-recharged'")
        .fetch_all(money.database.pool())
        .await
        .unwrap()
}

fn relay<T: Transport>(money: &Money, transport: T) -> Dispatcher<T> {
    Dispatcher::new(
        money.database.pool().clone(),
        transport,
        DispatcherConfig::default(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_credited_recharge_is_told_on_kafka_keyed_by_its_member_with_the_id_of_its_message() {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let credited = credited().await;
    let message_id = waiting(&credited.money).await;

    let sent = timeout(
        KAFKA_ANSWERS_WITHIN,
        money_service::wallet_recharges(
            credited.money.database.pool().clone(),
            &broker,
            &Metrics::default(),
        )
        .run_once(),
    )
    .await
    .unwrap()
    .unwrap();

    assert!(matches!(sent, Some(Outcome::Delivered(_))), "{sent:?}");
    assert!(waiting(&credited.money).await.is_empty());
    let records = records(&broker, TOPIC).await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].key.as_deref(), Some(credited.member.as_bytes()));
    let value: Value = serde_json::from_slice(records[0].value.as_deref().unwrap()).unwrap();
    assert_eq!(value["rechargingRequestId"], credited.id.as_str());
    assert_eq!(value["membershipId"], credited.member.as_str());
    assert_eq!(value["amount"], 700);
    assert!(value["rechargedAt"].is_string(), "{value}");
    assert_eq!(value["messageId"], message_id[0].to_string());
    assert_eq!(value.as_object().unwrap().len(), 5, "{value}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_credited_recharge_waits_while_kafka_is_unreachable_and_is_told_once_it_is_back() {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let credited = credited().await;
    let message_id = waiting(&credited.money).await;

    let unreachable = timeout(
        KAFKA_ANSWERS_WITHIN,
        money_service::wallet_recharges(
            credited.money.database.pool().clone(),
            "127.0.0.1:9",
            &Metrics::default(),
        )
        .run_once(),
    )
    .await
    .unwrap()
    .unwrap();
    let kept = waiting(&credited.money).await;
    credited
        .money
        .execute("UPDATE durably_outbox SET available_at = now() - interval '1 minute'")
        .await;
    timeout(
        KAFKA_ANSWERS_WITHIN,
        money_service::wallet_recharges(
            credited.money.database.pool().clone(),
            &broker,
            &Metrics::default(),
        )
        .run_once(),
    )
    .await
    .unwrap()
    .unwrap();

    assert!(
        matches!(unreachable, Some(Outcome::Retrying { .. })),
        "{unreachable:?}"
    );
    assert_eq!(kept, message_id);
    let records = records(&broker, TOPIC).await;
    assert_eq!(records.len(), 1);
    let value: Value = serde_json::from_slice(records[0].value.as_deref().unwrap()).unwrap();
    assert_eq!(value["messageId"], message_id[0].to_string());
}

struct DiesAfterKafkaHasIt {
    sent: WalletRecharges,
    held: Arc<Notify>,
    on_kafka: Arc<Notify>,
}

impl Transport for DiesAfterKafkaHasIt {
    fn kinds(&self) -> Vec<String> {
        self.sent.kinds()
    }

    async fn send(&self, message: &Message) -> Result<(), BoxError> {
        self.sent.send(message).await?;
        self.on_kafka.notify_one();
        self.held.notified().await;
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wallet_recharged_message_a_process_sent_before_it_stopped_is_sent_again_with_the_same_message_id()
 {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let credited = credited().await;
    let held = Arc::new(Notify::new());
    let on_kafka = Arc::new(Notify::new());
    let stopping = relay(
        &credited.money,
        DiesAfterKafkaHasIt {
            sent: WalletRecharges::new(&broker, &Metrics::default()),
            held: held.clone(),
            on_kafka: on_kafka.clone(),
        },
    );

    let (stopped, ()) = tokio::join!(stopping.run_once(), async {
        timeout(KAFKA_ANSWERS_WITHIN, on_kafka.notified())
            .await
            .unwrap();
        credited
            .money
            .execute("UPDATE durably_outbox SET lease_until = now() - interval '1 minute'")
            .await;
        let again = timeout(
            KAFKA_ANSWERS_WITHIN,
            money_service::wallet_recharges(
                credited.money.database.pool().clone(),
                &broker,
                &Metrics::default(),
            )
            .run_once(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(matches!(again, Some(Outcome::Delivered(_))), "{again:?}");
        held.notify_one();
    });

    assert!(
        matches!(stopped.unwrap(), Some(Outcome::Fenced(_))),
        "the stopped process did not take the message back"
    );
    let ids: Vec<Value> = records(&broker, TOPIC)
        .await
        .iter()
        .map(|record| {
            serde_json::from_slice::<Value>(record.value.as_deref().unwrap()).unwrap()["messageId"]
                .clone()
        })
        .collect();
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], ids[1]);
    assert!(waiting(&credited.money).await.is_empty());
}
