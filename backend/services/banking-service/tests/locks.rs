mod support;

use std::time::{Duration, Instant};

use reqwest::StatusCode;
use serde_json::json;
use support::{Banking, Reply, new_request_id, registration, transfer_body};

const ANSWERS_WITHIN: Duration = Duration::from_secs(5);

#[tokio::test]
async fn a_registration_that_waits_too_long_for_the_lock_of_a_member_is_told_to_try_again() {
    let service = Banking::start().await;
    service.members.answer("12", Reply::member(true));
    let body = registration("12", "100-6", true);
    let mut held = service.database.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 292))")
        .bind("12")
        .execute(&mut *held)
        .await
        .unwrap();
    let started = Instant::now();

    let (status, answer) = service
        .send_once(
            service
                .client()
                .post(format!("{}/banking/account/register", service.service))
                .header("content-type", "application/json")
                .body(body.clone()),
        )
        .await;
    let took = started.elapsed();
    drop(held);
    let (later, _) = service.post_json("/banking/account/register", &body).await;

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

#[tokio::test]
async fn a_transfer_that_waits_too_long_for_a_lock_is_told_to_try_again_and_is_sent_later() {
    let service = Banking::start().await;
    let body = transfer_body(&new_request_id(), "771", "4000");
    let mut held = service.database.begin().await.unwrap();
    sqlx::query("LOCK TABLE bank_transfer IN SHARE MODE")
        .execute(&mut *held)
        .await
        .unwrap();

    let (status, answer) = service
        .send_once(
            service
                .client()
                .post(format!("{}/banking/firmbanking/request", service.service))
                .header("content-type", "application/json")
                .body(body.clone()),
        )
        .await;
    drop(held);
    let (later, _) = service
        .post_json("/banking/firmbanking/request", &body)
        .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(answer["error"], json!("RECORD_BUSY"));
    assert_eq!(later, StatusCode::OK);
}
