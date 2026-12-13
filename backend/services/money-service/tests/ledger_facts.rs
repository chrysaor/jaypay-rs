mod support;

use std::{collections::BTreeSet, time::Duration};

use jaypay_common::metrics::Metrics;
use money_service::adapter::facts::TOPIC;
use outlast::outbox::Outcome;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::Row;
use support::{
    Money,
    kafka::{kafka, one_partition_topic, records},
    new_member, new_request_id, payment_body,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

const KAFKA_ANSWERS_WITHIN: Duration = Duration::from_secs(30);
const ASK_AGAIN_AFTER: Duration = Duration::from_millis(200);

async fn paid(money: &Money, id: &str, payer: &str, payee: &str, amount: i64) -> StatusCode {
    money
        .send(
            money
                .client()
                .post(format!("{}/money/decrease", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-service", "payment-service")
                .body(payment_body(id, payer, payee, amount, "90")),
        )
        .await
        .0
}

async fn kept_ids(money: &Money, entry_key: &str) -> Vec<Uuid> {
    sqlx::query_scalar("SELECT event_id FROM ledger_fact WHERE entry_key = $1")
        .bind(entry_key)
        .fetch_all(money.database.pool())
        .await
        .unwrap()
}

async fn waiting(money: &Money, entry_key: &str) -> Vec<(Uuid, Value)> {
    sqlx::query(
        "SELECT message_id, payload FROM outlast_outbox \
         WHERE kind = 'ledger-entry-posted' AND payload ->> 'entryKey' = $1",
    )
    .bind(entry_key)
    .fetch_all(money.database.pool())
    .await
    .unwrap()
    .into_iter()
    .map(|row| {
        (
            row.get("message_id"),
            row.get::<sqlx::types::Json<Value>, _>("payload").0,
        )
    })
    .collect()
}

async fn lines(money: &Money, entry_key: &str) -> Vec<Value> {
    sqlx::query(
        "SELECT account_type, account_owner, currency, amount FROM ledger_line \
         WHERE entry_key = $1 ORDER BY line_id",
    )
    .bind(entry_key)
    .fetch_all(money.database.pool())
    .await
    .unwrap()
    .into_iter()
    .map(|row| {
        json!({
            "accountType": row.get::<String, _>("account_type"),
            "accountOwner": row.get::<String, _>("account_owner"),
            "currency": row.get::<String, _>("currency"),
            "amount": row.get::<i64, _>("amount"),
        })
    })
    .collect()
}

async fn facts_waiting(money: &Money) -> i64 {
    money
        .count(
            "SELECT count(*) FROM outlast_outbox WHERE kind = $1",
            "ledger-entry-posted",
        )
        .await
}

async fn sent_until_none_waits(money: &Money, broker: &str) {
    let facts =
        money_service::ledger_facts(money.database.pool().clone(), broker, &Metrics::default());
    let mut failed = Vec::new();
    let sent = timeout(KAFKA_ANSWERS_WITHIN, async {
        while facts_waiting(money).await > 0 {
            match facts.run_once().await.unwrap() {
                Some(Outcome::Delivered(_)) | None => {}
                Some(other) => failed.push(format!("{other:?}")),
            }
            sleep(ASK_AGAIN_AFTER).await;
        }
    })
    .await;
    assert!(
        sent.is_ok(),
        "Kafka did not take the facts within {KAFKA_ANSWERS_WITHIN:?}: {failed:?}"
    );
}

async fn told(broker: &str, entry_keys: &[&str]) -> Vec<Value> {
    records(broker, TOPIC)
        .await
        .into_iter()
        .filter(|record| {
            record
                .key
                .as_deref()
                .is_some_and(|key| entry_keys.iter().any(|entry| entry.as_bytes() == key))
        })
        .map(|record| serde_json::from_slice(record.value.as_deref().unwrap()).unwrap())
        .collect()
}

#[tokio::test]
async fn a_posted_entry_leaves_one_fact_of_its_lines_under_the_id_the_ledger_keeps_and_a_refused_one_none()
 {
    let money = Money::start().await;
    let payer = money.member_with_balance(5000).await;
    let payee = new_member();
    let id = new_request_id();
    let refused = new_request_id();

    assert_eq!(
        paid(&money, &id, &payer, &payee, 3000).await,
        StatusCode::OK
    );
    assert_eq!(
        paid(&money, &id, &payer, &payee, 3000).await,
        StatusCode::OK
    );
    paid(&money, &refused, &payer, &payee, 9000).await;
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key = $1",
                &refused
            )
            .await,
        0
    );
    assert_eq!(money.balance_of(&payer).await, 2000);

    let kept = kept_ids(&money, &id).await;
    let facts = waiting(&money, &id).await;
    assert_eq!(kept.len(), 1);
    assert_eq!(facts.len(), 1);
    let (event_id, fact) = &facts[0];
    assert_eq!(*event_id, kept[0]);
    assert_eq!(fact["entryKey"], id.as_str());
    assert!(fact["postedAt"].is_string(), "{fact}");
    assert_eq!(fact["lines"], json!(lines(&money, &id).await));
    assert_eq!(fact["lines"].as_array().unwrap().len(), 3, "{fact}");
    assert!(kept_ids(&money, &refused).await.is_empty());
    assert!(waiting(&money, &refused).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_fact_of_an_entry_reaches_kafka_in_its_envelope_under_the_id_the_ledger_kept() {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let money = Money::start().await;
    let payer = money.member_with_balance(5000).await;
    let payee = new_member();
    let id = new_request_id();
    assert_eq!(
        paid(&money, &id, &payer, &payee, 3000).await,
        StatusCode::OK
    );

    sent_until_none_waits(&money, &broker).await;

    let kept = kept_ids(&money, &id).await;
    let told = told(&broker, &[&id]).await;
    assert!(!told.is_empty());
    for record in &told {
        assert_eq!(record["id"], kept[0].to_string());
        assert_eq!(record["type"], "ledger.entry-posted");
        assert_eq!(record["version"], 1);
        assert_eq!(record["subject"], id.as_str());
        assert_eq!(record["flowId"], Value::Null);
        assert_eq!(record["occurredAt"], record["payload"]["postedAt"]);
        assert_eq!(record["payload"]["entryKey"], id.as_str());
        assert_eq!(record["payload"]["lines"], json!(lines(&money, &id).await));
    }
    assert!(waiting(&money, &id).await.is_empty());
    assert_eq!(kept_ids(&money, &id).await, kept);
}

#[tokio::test(flavor = "multi_thread")]
async fn commands_are_posted_and_answered_while_kafka_is_unreachable_and_their_facts_arrive_once_it_is_back()
 {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let money = Money::start().await;
    let payer = money.member_with_balance(5000).await;
    let payee = new_member();
    let first = new_request_id();
    let second = new_request_id();
    let unreachable = money_service::ledger_facts(
        money.database.pool().clone(),
        "127.0.0.1:9",
        &Metrics::default(),
    );

    assert_eq!(
        paid(&money, &first, &payer, &payee, 1000).await,
        StatusCode::OK
    );
    let tried = timeout(KAFKA_ANSWERS_WITHIN, unreachable.run_once())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        paid(&money, &second, &payer, &payee, 2000).await,
        StatusCode::OK
    );
    let kept_while_down =
        waiting(&money, &first).await.len() + waiting(&money, &second).await.len();
    money
        .execute("UPDATE outlast_outbox SET available_at = now() - interval '1 minute'")
        .await;
    sent_until_none_waits(&money, &broker).await;

    assert!(matches!(tried, Some(Outcome::Retrying { .. })), "{tried:?}");
    assert_eq!(kept_while_down, 2);
    assert_eq!(money.balance_of(&payer).await, 2000);
    let kept: BTreeSet<String> = [
        kept_ids(&money, &first).await,
        kept_ids(&money, &second).await,
    ]
    .concat()
    .iter()
    .map(Uuid::to_string)
    .collect();
    let told: BTreeSet<String> = told(&broker, &[&first, &second])
        .await
        .iter()
        .map(|record| record["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(kept.len(), 2);
    assert_eq!(told, kept);
}
