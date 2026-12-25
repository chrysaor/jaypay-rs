mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{EventFlow, flow_id, step};
use time::{Duration, OffsetDateTime, macros::datetime};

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

    assert_eq!(listed["total"], 1);
    assert_eq!(listed["records"][0]["offset"], 7);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["endedHow"], "PROCESSED");
    assert_eq!(parked(&flows).await["total"], 0);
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
    assert_eq!(parked(&flows).await["total"], 0);
    assert_eq!(flows.rows("SELECT count(*) FROM flow_step").await, 0);
    assert_eq!(
        flows.rows("SELECT count(*) FROM kafka_parked_record WHERE ended_how = 'CLOSED' AND ended_by = 'operator-1'").await,
        1
    );
}

async fn park_at(flows: &EventFlow, offset: i64, parked_at: OffsetDateTime) {
    sqlx::query(
        "INSERT INTO kafka_parked_record (consumer_group, topic, kafka_partition, kafka_offset, record_value, error, tries, parked_at) \
         VALUES ('event-flow-service', $1, 2, $2, 'not json', 'PostgreSQL refuses a value of the record', 1, $3)",
    )
    .bind(TOPIC)
    .bind(offset)
    .bind(parked_at)
    .execute(flows.database.pool())
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn pages_the_parked_records_oldest_first_after_a_mark_that_tells_records_of_the_same_time_apart()
 {
    let flows = EventFlow::start().await;
    let same_time = datetime!(2026-12-01 00:00 UTC);
    park_at(&flows, 9, same_time - Duration::seconds(200)).await;
    park_at(&flows, 6, same_time).await;
    park_at(&flows, 5, same_time).await;
    let offsets = |body: &Value| {
        body["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| record["offset"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };

    let (code, first) = flows.text("/flows/parked-records?size=2").await;
    let first: Value = serde_json::from_str(&first).unwrap();
    let mark = first["nextAfter"].as_str().unwrap().to_owned();
    let (_, second) = flows
        .text(&format!("/flows/parked-records?size=2&after={mark}"))
        .await;
    let second: Value = serde_json::from_str(&second).unwrap();

    assert_eq!(code, StatusCode::OK, "{first}");
    assert_eq!(offsets(&first), [9, 5], "{first}");
    assert_eq!(first["total"], 3, "{first}");
    assert_eq!(offsets(&second), [6], "{second}");
    assert_eq!(second["nextAfter"], Value::Null, "{second}");
    assert_eq!(parked(&flows).await["total"], 3);
    for refused in ["?size=0", "?after=x", "?size=2&size=3", "?before=1"] {
        let (code, body) = flows.text(&format!("/flows/parked-records{refused}")).await;
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(code, StatusCode::BAD_REQUEST, "{refused} {body}");
        assert_eq!(body["error"], "INVALID_QUEUE_PAGE", "{refused} {body}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_without_a_page_gets_the_first_fifty_parked_records_and_the_mark_of_the_next_page()
 {
    let flows = EventFlow::start().await;
    let oldest = datetime!(2026-12-01 00:00 UTC);
    for offset in 0..51 {
        park_at(&flows, offset, oldest + Duration::seconds(offset)).await;
    }

    let first = parked(&flows).await;
    let mark = first["nextAfter"].as_str().unwrap();
    let (_, second) = flows
        .text(&format!("/flows/parked-records?after={mark}"))
        .await;
    let second: Value = serde_json::from_str(&second).unwrap();

    assert_eq!(first["records"].as_array().unwrap().len(), 50);
    assert_eq!(first["records"][0]["offset"], 0, "{first}");
    assert_eq!(first["total"], 51, "{first}");
    assert!(first.get("count").is_none(), "{first}");
    assert_eq!(second["records"].as_array().unwrap().len(), 1);
    assert_eq!(second["records"][0]["offset"], 50, "{second}");
    assert_eq!(second["nextAfter"], Value::Null, "{second}");
}
