mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{EventFlow, flow_id, step};
use time::OffsetDateTime;

const TOPIC: &str = jaypay_common::flow::TOPIC;

async fn park(flows: &EventFlow, offset: i64, value: &str) {
    sqlx::query(
        "INSERT INTO kafka_parked_record (consumer_group, topic, kafka_partition, kafka_offset, record_value, error, tries) \
         VALUES ('event-flow-service', $1, 2, $2, $3, 'PostgreSQL refuses a value of the record', 1)",
    )
    .bind(TOPIC)
    .bind(offset)
    .bind(value.as_bytes())
    .execute(flows.database.pool())
    .await
    .unwrap();
}

async fn end(flows: &EventFlow, offset: i64, action: &str) -> (StatusCode, Value) {
    let response = flows
        .client()
        .post(format!(
            "{}/flows/parked-records/{TOPIC}/2/{offset}/{action}",
            flows.service
        ))
        .header("x-jaypay-staff", "operator-1")
        .json(&json!({"reasonCode": "OTHER", "reason": "Checked with the sender"}))
        .send()
        .await
        .unwrap();
    (response.status(), response.json().await.unwrap())
}

async fn parked(flows: &EventFlow) -> Value {
    let (status, body) = flows.text("/flows/parked-records").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parked_step_processed_again_is_recorded_once_and_leaves_the_list() {
    let flows = EventFlow::start().await;
    let id = flow_id();
    let record = step(
        "RECHARGE",
        &id,
        "RECHARGE_REQUESTED",
        "money-service",
        "SUCCEEDED",
        None,
        OffsetDateTime::now_utc(),
    );
    flows.send(&record).await;
    park(&flows, 7, &record).await;
    let listed = parked(&flows).await;

    let (status, body) = end(&flows, 7, "process-again").await;

    assert_eq!(listed["count"], 1);
    assert_eq!(listed["records"][0]["offset"], 7);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["endedHow"], "PROCESSED");
    assert_eq!(parked(&flows).await["count"], 0);
    assert_eq!(flows.rows("SELECT count(*) FROM flow_step").await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parked_record_that_is_no_step_is_still_refused_and_can_be_closed() {
    let flows = EventFlow::start().await;
    park(&flows, 7, "not json").await;

    let (still, refused) = end(&flows, 7, "process-again").await;
    let (closed, body) = end(&flows, 7, "close").await;

    assert_eq!(still, StatusCode::CONFLICT);
    assert_eq!(refused["error"], "RECORD_STILL_REFUSED");
    assert_eq!(closed, StatusCode::OK, "{body}");
    assert_eq!(parked(&flows).await["count"], 0);
    assert_eq!(flows.rows("SELECT count(*) FROM flow_step").await, 0);
    assert_eq!(
        flows.rows("SELECT count(*) FROM kafka_parked_record WHERE ended_how = 'CLOSED' AND ended_by = 'operator-1'").await,
        1
    );
}
