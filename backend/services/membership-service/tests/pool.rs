mod support;

use std::time::{Duration, Instant};

use jaypay_common::database::POOL_WAIT;
use reqwest::StatusCode;
use serde_json::json;
use support::{Membership, id};

const ANSWERS_WITHIN: Duration = Duration::from_secs(8);

#[tokio::test]
async fn a_read_that_gets_no_connection_is_told_to_try_again_and_answers_once_one_is_free() {
    let service = Membership::start().await;
    let member = id(&service
        .sign_up("Kim", "kim@example.com", "Seoul", true)
        .await);
    let every = usize::try_from(service.database.usage().max).unwrap();
    let mut held = Vec::new();
    for _ in 0..every {
        held.push(service.database.acquire().await.unwrap());
    }
    let started = Instant::now();

    let (status, answer) = service.get(&format!("/memberships/{member}")).await;
    let took = started.elapsed();
    drop(held);
    let (later, _) = service.get(&format!("/memberships/{member}")).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer["error"], json!("DATABASE_BUSY"));
    assert!(
        took >= POOL_WAIT,
        "answered after {took:?}, before the wait"
    );
    assert!(took < ANSWERS_WITHIN, "answered after {took:?}");
    assert_eq!(later, StatusCode::OK);
}
