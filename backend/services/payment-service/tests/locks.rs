mod support;

use std::time::{Duration, Instant};

use reqwest::StatusCode;
use serde_json::json;
use support::{Payment, payment, request_id};

const ANSWERS_WITHIN: Duration = Duration::from_secs(5);

#[tokio::test]
async fn a_payment_that_waits_too_long_for_a_lock_is_told_to_try_again() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(20_000);
    let merchant = service.jaypay.merchant();
    let body = payment(&request_id(), &payer, &merchant, "1000");
    let mut held = service.database.begin().await.unwrap();
    sqlx::query("LOCK TABLE payment IN SHARE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let started = Instant::now();

    let (status, answer) = service
        .send_once(
            service
                .client()
                .post(format!("{}/payment/request", service.service))
                .header("content-type", "application/json")
                .body(body.clone()),
        )
        .await;
    let took = started.elapsed();
    drop(held);
    let (later, _) = service.post(&body).await;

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
