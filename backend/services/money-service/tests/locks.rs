mod support;

use std::time::{Duration, Instant};

use reqwest::StatusCode;
use serde_json::json;
use support::{Money, change_body, new_member, new_request_id};

const ANSWERS_WITHIN: Duration = Duration::from_secs(5);

#[tokio::test]
async fn a_top_up_that_waits_too_long_for_the_row_of_a_wallet_is_told_to_try_again() {
    let service = Money::start().await;
    let member = new_member();
    service
        .post_json(
            "/money/increase",
            &change_body(&new_request_id(), &member, "1000"),
        )
        .await;
    let body = change_body(&new_request_id(), &member, "1000");
    let mut held = service.database.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM wallet WHERE membership_id::text = $1 FOR UPDATE")
        .bind(&member)
        .execute(&mut *held)
        .await
        .unwrap();
    let started = Instant::now();

    let (status, answer) = service
        .send_once(
            service
                .client()
                .post(format!("{}/money/increase", service.service))
                .header("content-type", "application/json")
                .body(body.clone()),
        )
        .await;
    let took = started.elapsed();
    drop(held);
    let (later, _) = service.post_json("/money/increase", &body).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(answer["error"], json!("RECORD_BUSY"));
    assert!(took < ANSWERS_WITHIN, "answered after {took:?}");
    assert_eq!(later, StatusCode::OK);
    let given_back = Instant::now();
    while service.database.usage().active > 0 && given_back.elapsed() < ANSWERS_WITHIN {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(service.database.usage().active, 0);
}
