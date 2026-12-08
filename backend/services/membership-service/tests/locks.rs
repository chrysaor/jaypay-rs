mod support;

use std::time::{Duration, Instant};

use reqwest::StatusCode;
use serde_json::json;
use support::{Membership, edit, id};

const ANSWERS_WITHIN: Duration = Duration::from_secs(5);

#[tokio::test]
async fn a_change_that_waits_too_long_for_the_row_of_a_member_is_told_to_try_again() {
    let service = Membership::start().await;
    let member = id(&service
        .sign_up("Kim", "kim@example.com", "Seoul", true)
        .await);
    let path = format!("/memberships/{member}");
    let body = edit(&member.to_string(), "Kim Jay", "jay@example.com", "Jeju");
    let mut held = service.database.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM membership WHERE membership_id = $1 FOR UPDATE")
        .bind(member)
        .execute(&mut *held)
        .await
        .unwrap();
    let started = Instant::now();

    let (status, answer) = service.put_as_staff(&path, &body).await;
    let took = started.elapsed();
    drop(held);
    let (later, _) = service.put_as_staff(&path, &body).await;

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
