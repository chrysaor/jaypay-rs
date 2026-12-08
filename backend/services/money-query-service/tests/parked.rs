mod support;

use jaypay_common::metrics::Metrics;
use money_query_service::adapter::kafka::TOPIC;
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::time::Duration;
use support::{Kafka, MoneyQuery, Postgres, member, recharged};
use tokio::time::sleep;

const PLACE: &str = "jaypay.wallet.recharged/0/4";

fn reason() -> Value {
    json!({"reasonCode": "OTHER", "reason": "Checked with money-service", "reference": "TICKET-7"})
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_that_is_not_a_recharge_is_parked_and_the_recharge_behind_it_is_counted() {
    let (kafka, postgres) = tokio::join!(Kafka::start(), Postgres::start());
    let query = MoneyQuery::start_on(postgres).await;
    kafka.topic(TOPIC, 1).await;
    let payer = member();
    kafka.produce(TOPIC, 0, "not json").await;
    kafka.produce(TOPIC, 0, &recharged(&payer, 3000)).await;

    let consumer = money_query_service::consume_wallet_recharges(
        &kafka.broker,
        query.database.clone(),
        &Metrics::default(),
        query.totals.clone(),
    );
    for _ in 0..600 {
        if query.total_of(&payer).await == 3000 {
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    consumer.stop();

    assert_eq!(query.total_of(&payer).await, 3000);
    let parked = query.parked().await;
    assert_eq!(parked["count"], 1);
    let record = &parked["records"][0];
    assert_eq!(record["topic"], TOPIC);
    assert_eq!(record["partition"], 0);
    assert_eq!(record["offset"], 0);
    assert_eq!(record["value"], "not json");
    assert_eq!(record["tries"], 1);
    assert!(
        record["error"]
            .as_str()
            .unwrap()
            .starts_with("The record is not JSON of a recharge")
    );
    assert!(record["parkedAt"].is_string());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parked_recharge_processed_again_is_counted_once_and_leaves_the_list() {
    let query = MoneyQuery::start().await;
    let payer = member();
    query.park(4, &recharged(&payer, 3000)).await;

    let (status, body) = query
        .end_parked(PLACE, "process-again", Some("operator-1"), &reason())
        .await;
    let (again, refused) = query
        .end_parked(PLACE, "process-again", Some("operator-1"), &reason())
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"topic": TOPIC, "partition": 0, "offset": 4, "endedHow": "PROCESSED", "endedBy": "operator-1"})
    );
    assert_eq!(again, StatusCode::CONFLICT);
    assert_eq!(refused["error"], "RECORD_NOT_OPEN");
    assert_eq!(query.total_of(&payer).await, 3000);
    assert_eq!(query.parked().await["count"], 0);
    assert_eq!(
        query
            .text("SELECT ended_by || ' ' || ended_code || ' ' || ended_note || ' ' || ended_reference FROM kafka_parked_record")
            .await
            .as_deref(),
        Some("operator-1 OTHER Checked with money-service TICKET-7")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parked_recharge_that_was_counted_before_is_not_counted_twice_when_processed_again() {
    let query = MoneyQuery::start().await;
    let payer = member();
    let record = recharged(&payer, 3000);
    query.send(&record).await;
    query.park(4, &record).await;

    let (status, _) = query
        .end_parked(PLACE, "process-again", Some("operator-1"), &reason())
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(query.total_of(&payer).await, 3000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_that_is_still_refused_stays_in_the_list_until_it_is_closed_with_a_reason() {
    let query = MoneyQuery::start().await;
    query.park(4, "not json").await;

    let (still, refused) = query
        .end_parked(PLACE, "process-again", Some("operator-1"), &reason())
        .await;
    let listed = query.parked().await;
    let (closed, body) = query
        .end_parked(PLACE, "close", Some("operator-1"), &reason())
        .await;

    assert_eq!(still, StatusCode::CONFLICT);
    assert_eq!(refused["error"], "RECORD_STILL_REFUSED");
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["records"][0]["tries"], 2);
    assert_eq!(closed, StatusCode::OK, "{body}");
    assert_eq!(body["endedHow"], "CLOSED");
    assert_eq!(query.parked().await["count"], 0);
    assert_eq!(
        query.rows("SELECT count(*) FROM kafka_parked_record").await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ending_a_parked_record_needs_a_staff_member_a_reason_and_a_record_that_was_parked() {
    let query = MoneyQuery::start().await;
    query.park(4, "not json").await;

    for action in ["process-again", "close"] {
        let (unnamed, body) = query.end_parked(PLACE, action, None, &reason()).await;
        assert_eq!(unnamed, StatusCode::FORBIDDEN, "{action}");
        assert_eq!(body["error"], "STAFF_NOT_NAMED");
        let (without_reason, _) = query
            .end_parked(
                PLACE,
                action,
                Some("operator-1"),
                &json!({"reasonCode": "OTHER"}),
            )
            .await;
        assert_eq!(without_reason, StatusCode::BAD_REQUEST, "{action}");
        for place in ["jaypay.wallet.recharged/0/5", "jaypay.wallet.recharged/x/4"] {
            let (unknown, body) = query
                .end_parked(place, action, Some("operator-1"), &reason())
                .await;
            assert_eq!(unknown, StatusCode::NOT_FOUND, "{action} {place}");
            assert_eq!(body["error"], "RECORD_NOT_PARKED");
        }
    }
    assert_eq!(query.parked().await["count"], 1);
}
