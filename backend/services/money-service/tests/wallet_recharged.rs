mod support;

use jaypay_common::metrics::Metrics;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use money_service::adapter::recharge::{TOPIC, WalletRecharges};
use outlast::outbox::{BoxError, Dispatcher, DispatcherConfig, Message, Outcome, Transport};
use serde_json::{Value, json};
use support::{
    Money, Process, TEST_TIMEOUT,
    banking::Banking,
    change_body,
    kafka::{kafka, one_partition_topic, records},
    new_request_id,
};
use tokio::{
    sync::Notify,
    time::{sleep, timeout},
};
use uuid::Uuid;

const KAFKA_ANSWERS_WITHIN: Duration = Duration::from_secs(30);
const KAFKA_STALLS_FOR: Duration = Duration::from_secs(3);
const ASK_AGAIN_AFTER: Duration = Duration::from_millis(200);

struct Credited {
    money: Money,
    process: Process,
    member: String,
    id: String,
}

impl Credited {
    async fn again(&self) -> String {
        let id = new_request_id();
        let (status, body) = self
            .money
            .post_json(
                "/money/increase-eda",
                &change_body(&id, &self.member, "300"),
            )
            .await;
        assert_eq!(status, reqwest::StatusCode::OK, "{body}");
        self.money.settle(&self.process).await;
        self.money
            .tell_as_the_release_before_did(&id, &self.member, 300)
            .await;
        self.money.new_steps_are_due().await;
        id
    }

    async fn act(&self, path: &str) -> (reqwest::StatusCode, Value) {
        let response = self
            .money
            .client()
            .post(format!("{}{path}", self.money.service))
            .header("x-jaypay-staff", "operator-kim")
            .json(&json!({"reasonCode": "SYSTEM_FAULT", "reason": "Kafka refuses the record"}))
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn set_aside(&self) -> Vec<Value> {
        let (status, body) = self.money.get("/money/late-work").await;
        assert_eq!(status, reqwest::StatusCode::OK, "{body}");
        body["setAside"].as_array().unwrap().clone()
    }
}

async fn told_on(broker: &str) -> Vec<Value> {
    records(broker, TOPIC)
        .await
        .iter()
        .map(|record| serde_json::from_slice(record.value.as_deref().unwrap()).unwrap())
        .collect()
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
    money
        .tell_as_the_release_before_did(&id, &member, 700)
        .await;
    money.new_steps_are_due().await;
    Credited {
        money,
        process,
        member,
        id,
    }
}

async fn waiting(money: &Money) -> Vec<Uuid> {
    sqlx::query_scalar("SELECT message_id FROM outlast_outbox WHERE kind = 'wallet-recharged'")
        .fetch_all(money.database.pool())
        .await
        .unwrap()
}

async fn last_error(money: &Money) -> Option<String> {
    sqlx::query_scalar("SELECT last_error FROM outlast_outbox WHERE kind = 'wallet-recharged'")
        .fetch_optional(money.database.pool())
        .await
        .unwrap()
        .flatten()
}

async fn told(money: &Money, broker: &str) -> Uuid {
    let mut failed = Vec::new();
    let delivered = timeout(KAFKA_ANSWERS_WITHIN, async {
        loop {
            let outcome = money_service::wallet_recharges(
                money.database.pool().clone(),
                broker,
                &Metrics::default(),
            )
            .run_once()
            .await
            .unwrap();
            match outcome {
                Some(Outcome::Delivered(id)) => return id,
                Some(other) => failed.push(format!("{other:?}: {:?}", last_error(money).await)),
                None => {}
            }
            sleep(ASK_AGAIN_AFTER).await;
        }
    })
    .await;
    delivered.unwrap_or_else(|_| {
        panic!("Kafka did not take the message within {KAFKA_ANSWERS_WITHIN:?}: {failed:?}")
    })
}

fn relay<T: Transport>(money: &Money, transport: T) -> Dispatcher<T> {
    Dispatcher::new(
        money.database.pool().clone(),
        transport,
        DispatcherConfig::default(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_the_release_before_left_in_the_outbox_is_told_on_kafka_with_the_id_of_its_message()
 {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let credited = credited().await;
    let message_id = waiting(&credited.money).await;

    let sent = told(&credited.money, &broker).await;

    assert_eq!(sent, message_id[0]);
    assert!(waiting(&credited.money).await.is_empty());
    let records = records(&broker, TOPIC).await;
    assert!(!records.is_empty());
    let record = records.last().unwrap();
    assert_eq!(record.key.as_deref(), Some(credited.member.as_bytes()));
    let value: Value = serde_json::from_slice(record.value.as_deref().unwrap()).unwrap();
    assert_eq!(value["rechargingRequestId"], credited.id.as_str());
    assert_eq!(value["membershipId"], credited.member.as_str());
    assert_eq!(value["amount"], 700);
    assert!(value["rechargedAt"].is_string(), "{value}");
    assert_eq!(value["messageId"], message_id[0].to_string());
    assert_eq!(value.as_object().unwrap().len(), 5, "{value}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_credited_recharge_that_kafka_answers_too_late_is_told_once_kafka_answers() {
    let (kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let credited = credited().await;
    let message_id = waiting(&credited.money).await;

    kafka.pause().await.unwrap();
    let resumed = tokio::spawn(async move {
        sleep(KAFKA_STALLS_FOR).await;
        kafka.unpause().await.unwrap();
        kafka
    });
    let sent = told(&credited.money, &broker).await;
    let _kafka = resumed.await.unwrap();

    assert_eq!(sent, message_id[0]);
    assert!(waiting(&credited.money).await.is_empty());
    let records = records(&broker, TOPIC).await;
    assert!(!records.is_empty());
    for record in records {
        let value: Value = serde_json::from_slice(record.value.as_deref().unwrap()).unwrap();
        assert_eq!(value["messageId"], message_id[0].to_string());
    }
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
        .execute("UPDATE outlast_outbox SET available_at = now() - interval '1 minute'")
        .await;
    told(&credited.money, &broker).await;

    assert!(
        matches!(unreachable, Some(Outcome::Retrying { .. })),
        "{unreachable:?}"
    );
    assert_eq!(kept, message_id);
    let records = records(&broker, TOPIC).await;
    assert!(!records.is_empty());
    for record in records {
        let value: Value = serde_json::from_slice(record.value.as_deref().unwrap()).unwrap();
        assert_eq!(value["messageId"], message_id[0].to_string());
    }
}

struct DiesAfterKafkaHasIt {
    sent: WalletRecharges,
    held: Arc<Notify>,
    on_kafka: Arc<Notify>,
    failed: Arc<Mutex<Vec<String>>>,
}

impl Transport for DiesAfterKafkaHasIt {
    fn kinds(&self) -> Vec<String> {
        self.sent.kinds()
    }

    async fn send(&self, message: &Message) -> Result<(), BoxError> {
        while let Err(failure) = self.sent.send(message).await {
            self.failed.lock().unwrap().push(failure.to_string());
            sleep(ASK_AGAIN_AFTER).await;
        }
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
    let failed = Arc::new(Mutex::new(Vec::new()));
    let stopping = relay(
        &credited.money,
        DiesAfterKafkaHasIt {
            sent: WalletRecharges::new(&broker, &Metrics::default()),
            held: held.clone(),
            on_kafka: on_kafka.clone(),
            failed: failed.clone(),
        },
    );

    let (stopped, ()) = tokio::join!(stopping.run_once(), async {
        timeout(KAFKA_ANSWERS_WITHIN, on_kafka.notified())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "Kafka did not take the message within {KAFKA_ANSWERS_WITHIN:?}: {:?}",
                    failed.lock().unwrap()
                )
            });
        credited
            .money
            .execute("UPDATE outlast_outbox SET lease_until = now() - interval '1 minute'")
            .await;
        told(&credited.money, &broker).await;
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
    assert!(ids.len() >= 2, "{ids:?}");
    assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
    assert!(waiting(&credited.money).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_set_aside_lets_the_next_one_of_its_member_go_and_reaches_kafka_once_when_sent_again()
 {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let credited = credited().await;
    let first = waiting(&credited.money).await[0];
    let later = credited.again().await;

    let (status, body) = credited
        .act(&format!("/money/late-work/messages/{first}/set-aside"))
        .await;
    let listed = credited.set_aside().await;
    let second = told(&credited.money, &broker).await;
    let before = told_on(&broker).await;
    let (again, answer) = credited
        .act(&format!("/money/late-work/set-aside/{first}/send-again"))
        .await;
    let (twice, refusal) = credited
        .act(&format!("/money/late-work/set-aside/{first}/send-again"))
        .await;
    let carried = told(&credited.money, &broker).await;
    let after = told_on(&broker).await;

    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"messageId": first.to_string(), "requestId": credited.id, "outcome": "SET_ASIDE"})
    );
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["messageId"], first.to_string(), "{listed:?}");
    assert_eq!(listed[0]["requestId"], credited.id.as_str(), "{listed:?}");
    assert_eq!(
        listed[0]["membershipId"],
        credited.member.as_str(),
        "{listed:?}"
    );
    assert_ne!(second, first);
    assert_eq!(before.len(), 1, "{before:?}");
    assert_eq!(before[0]["rechargingRequestId"], later.as_str());
    assert_eq!(again, reqwest::StatusCode::OK, "{answer}");
    assert_eq!(
        answer,
        json!({"messageId": first.to_string(), "requestId": credited.id, "outcome": "WAITING"})
    );
    assert_eq!(twice, reqwest::StatusCode::CONFLICT, "{refusal}");
    assert_eq!(refusal["error"], "MESSAGE_NOT_SET_ASIDE", "{refusal}");
    assert_ne!(carried, first);
    assert_eq!(after.len(), 2, "{after:?}");
    assert_eq!(after[1]["rechargingRequestId"], credited.id.as_str());
    assert_eq!(after[1]["messageId"], first.to_string());
    assert_eq!(after[1]["amount"], 700);
    assert_eq!(after[1].as_object().unwrap().len(), 5, "{}", after[1]);
    assert!(waiting(&credited.money).await.is_empty());
    assert_eq!(credited.set_aside().await, Vec::<Value>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_that_is_set_aside_a_second_time_keeps_the_id_it_was_first_published_with() {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let credited = credited().await;
    let first = waiting(&credited.money).await[0];
    credited
        .act(&format!("/money/late-work/messages/{first}/set-aside"))
        .await;
    credited
        .act(&format!("/money/late-work/set-aside/{first}/send-again"))
        .await;
    let republished = waiting(&credited.money).await[0];

    let (status, body) = credited
        .act(&format!(
            "/money/late-work/messages/{republished}/set-aside"
        ))
        .await;
    let listed = credited.set_aside().await;
    let (again, answer) = credited
        .act(&format!("/money/late-work/set-aside/{first}/send-again"))
        .await;
    told(&credited.money, &broker).await;
    let after = told_on(&broker).await;

    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["messageId"], first.to_string(), "{body}");
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["messageId"], first.to_string(), "{listed:?}");
    assert_eq!(again, reqwest::StatusCode::OK, "{answer}");
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!(after[0]["messageId"], first.to_string());
}
