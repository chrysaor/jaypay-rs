mod support;

use std::time::Duration;

use axum::http::Method;
use reqwest::StatusCode;
use serde_json::Value;
use support::{Keycloak, Membership, Reply, STAFF, TEST_TIMEOUT, sign_up};

const ATTEMPTS: i32 = 5;
const CHECK_AGAIN: &str = r#"{"reasonCode":"CONFIRMED_WITH_THE_OTHER_SIDE","reason":"Checked in Keycloak","reference":"ticket-7"}"#;

async fn leave_pending(service: &Membership, name: &str, email: &str) -> i64 {
    service.keycloak.answer(|script| {
        script.create = Reply::with(201, "").late(TEST_TIMEOUT + Duration::from_millis(500));
        script.lookup = Reply::with(500, "");
    });
    let (status, answer) = service
        .post_json("/memberships", &sign_up(name, email, "Seoul", false))
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    let id: i64 = sqlx::query_scalar("SELECT max(membership_id) FROM membership")
        .fetch_one(service.database.pool())
        .await
        .unwrap();
    service.keycloak.answer(|script| {
        script.create = Reply::with(201, "");
    });
    id
}

async fn pending(service: &Membership) -> Vec<Value> {
    let (status, listed) = service.get_as_staff("/memberships/pending-accounts").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    listed.as_array().unwrap().clone()
}

async fn actions(service: &Membership, id: i64) -> Vec<(String, String, String, Option<String>)> {
    sqlx::query_as(
        "SELECT action, outcome, acted_by, staff FROM member_account_action \
         WHERE membership_id = $1 ORDER BY action_id",
    )
    .bind(id)
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

async fn undone(service: &Membership, id: i64) -> Vec<(String, Option<String>)> {
    sqlx::query_as(
        "SELECT changed_by, reason_code FROM membership_change \
         WHERE membership_id = $1 AND value_after IS NULL AND field = 'NAME'",
    )
    .bind(id)
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_sign_up_stopped_between_the_member_row_and_the_account_reads_pending_until_the_account_is_made()
 {
    let service = Membership::start().await;
    service.keycloak.answer(|script| {
        script.create = Reply::with(201, "").late(Duration::from_millis(700));
    });
    let signing_up = {
        let client = service.client().clone();
        let url = format!("{}/memberships", service.service);
        tokio::spawn(async move {
            client
                .post(url)
                .header("content-type", "application/json")
                .body(sign_up("Kim", "kim@example.com", "Seoul", false))
                .send()
                .await
                .unwrap()
                .status()
        })
    };
    while service.keycloak.calls_to(Method::POST, "/users").is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert_eq!(service.account_state(1).await.as_deref(), Some("PENDING"));
    let listed = pending(&service).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["membershipId"], "1");
    assert_eq!(listed[0]["checks"], 0);
    assert_eq!(listed[0]["givenUp"], false);
    assert!(listed[0]["pendingSince"].is_string());

    assert_eq!(signing_up.await.unwrap(), StatusCode::OK);
    assert_eq!(service.account_state(1).await.as_deref(), Some("CREATED"));
    assert!(pending(&service).await.is_empty());
}

#[tokio::test]
async fn the_check_completes_a_pending_member_whose_account_exists_and_undoes_one_without_it() {
    let service = Membership::start().await;
    let kim = leave_pending(&service, "Kim", "kim@example.com").await;
    let lee = leave_pending(&service, "Lee", "lee@example.com").await;
    assert_eq!(pending(&service).await.len(), 2);

    service.keycloak.answer(|script| {
        script.lookup = Reply::with(
            200,
            Keycloak::has_account(&kim.to_string(), "kim@example.com"),
        );
    });
    let given_up = service
        .memberships
        .check_pending_accounts(Duration::ZERO, ATTEMPTS)
        .await
        .unwrap();
    assert_eq!(given_up, 0);
    assert_eq!(service.account_state(kim).await.as_deref(), Some("CREATED"));
    assert_eq!(
        actions(&service, kim).await,
        vec![(
            "CHECK".to_owned(),
            "ACCOUNT_CREATED".to_owned(),
            "SYSTEM".to_owned(),
            None
        )]
    );

    service
        .keycloak
        .answer(|script| script.lookup = Reply::with(200, "[]"));
    service
        .memberships
        .check_pending_accounts(Duration::ZERO, ATTEMPTS)
        .await
        .unwrap();
    assert!(service.stored(lee).await.is_none());
    assert_eq!(
        undone(&service, lee).await,
        vec![("SYSTEM".to_owned(), Some("SIGN_UP_UNDONE".to_owned()))]
    );
    assert_eq!(
        actions(&service, lee).await,
        vec![(
            "CHECK".to_owned(),
            "ACCOUNT_MISSING".to_owned(),
            "SYSTEM".to_owned(),
            None
        )]
    );
    assert!(pending(&service).await.is_empty());
}

#[tokio::test]
async fn the_check_waits_for_a_sign_up_that_may_still_run_and_gives_up_after_its_attempts() {
    let service = Membership::start().await;
    let park = leave_pending(&service, "Park", "park@example.com").await;

    service
        .memberships
        .check_pending_accounts(Duration::from_secs(600), ATTEMPTS)
        .await
        .unwrap();
    assert!(actions(&service, park).await.is_empty());

    let mut given_up = 0;
    for _ in 0..ATTEMPTS + 1 {
        given_up = service
            .memberships
            .check_pending_accounts(Duration::ZERO, ATTEMPTS)
            .await
            .unwrap();
    }
    assert_eq!(given_up, 1);
    assert_eq!(actions(&service, park).await.len(), ATTEMPTS as usize);
    let listed = pending(&service).await;
    assert_eq!(listed[0]["checks"], ATTEMPTS);
    assert_eq!(listed[0]["givenUp"], true);
    assert_eq!(
        service.account_state(park).await.as_deref(),
        Some("PENDING")
    );
}

#[tokio::test]
async fn staff_checks_a_pending_member_again_with_a_reason_and_only_staff_may() {
    let service = Membership::start().await;
    let park = leave_pending(&service, "Park", "park@example.com").await;
    let choi = leave_pending(&service, "Choi", "choi@example.com").await;
    let path = |id: i64| format!("/memberships/pending-accounts/{id}/check-again");

    let (status, _) = service.post_json(&path(park), CHECK_AGAIN).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, answer) = service.post_as_staff(&path(park), CHECK_AGAIN).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(answer["error"], "ACCOUNTS_NOT_AVAILABLE");

    service.keycloak.answer(|script| {
        script.lookup = Reply::with(
            200,
            Keycloak::has_account(&park.to_string(), "park@example.com"),
        );
    });
    let (status, answer) = service.post_as_staff(&path(park), CHECK_AGAIN).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["membershipId"], park.to_string());
    assert_eq!(answer["outcome"], "ACCOUNT_CREATED");
    assert_eq!(
        service.account_state(park).await.as_deref(),
        Some("CREATED")
    );
    assert_eq!(
        actions(&service, park).await,
        vec![
            (
                "CHECK_AGAIN".to_owned(),
                "NOT_ANSWERED".to_owned(),
                "STAFF".to_owned(),
                Some(STAFF.to_owned())
            ),
            (
                "CHECK_AGAIN".to_owned(),
                "ACCOUNT_CREATED".to_owned(),
                "STAFF".to_owned(),
                Some(STAFF.to_owned())
            ),
        ]
    );
    let (status, answer) = service.post_as_staff(&path(park), CHECK_AGAIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    assert_eq!(answer["error"], "PENDING_ACCOUNT_NOT_FOUND");

    service
        .keycloak
        .answer(|script| script.lookup = Reply::with(200, "[]"));
    let (status, answer) = service.post_as_staff(&path(choi), CHECK_AGAIN).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "SIGN_UP_UNDONE");
    assert!(service.stored(choi).await.is_none());
    assert_eq!(
        undone(&service, choi).await,
        vec![(
            "STAFF".to_owned(),
            Some("CONFIRMED_WITH_THE_OTHER_SIDE".to_owned())
        )]
    );
}
