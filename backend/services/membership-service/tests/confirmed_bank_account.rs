mod support;

use std::time::Duration;

use axum::http::Method;
use reqwest::{RequestBuilder, StatusCode};
use serde_json::{Value, json};
use support::{CALLER, Membership, STAFF, assert_refused, id};
use tokio::time::sleep;

const BANKING: &str = "banking-service";
const TOLD: &str = "A service told that the bank confirmed an account the member registered";

type Change = (
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

async fn changes_of_valid(service: &Membership, member: i64) -> Vec<Change> {
    sqlx::query_as(
        "SELECT value_before, value_after, changed_by, reason_code, reason, service, service_proof \
         FROM membership_change WHERE membership_id = $1 AND field = 'VALID' \
         AND value_before IS NOT NULL ORDER BY change_id",
    )
    .bind(member)
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

fn made_valid() -> Change {
    (
        Some("false".to_owned()),
        Some("true".to_owned()),
        "SYSTEM".to_owned(),
        Some("BANK_ACCOUNT_CONFIRMED".to_owned()),
        Some(TOLD.to_owned()),
        Some(BANKING.to_owned()),
        Some("DECLARED".to_owned()),
    )
}

async fn member_who_is_not_valid(service: &Membership) -> i64 {
    let member = id(&service
        .sign_up("Kim", "kim@example.com", "Seoul", false)
        .await);
    sqlx::query("UPDATE membership SET is_valid = false WHERE membership_id = $1")
        .bind(member)
        .execute(service.database.pool())
        .await
        .unwrap();
    member
}

fn told(service: &Membership, member: &str) -> RequestBuilder {
    service.client().put(format!(
        "{}/memberships/{member}/confirmed-bank-account",
        service.service
    ))
}

fn told_by_banking(service: &Membership, member: &str) -> RequestBuilder {
    told(service, member).header("x-jaypay-service", BANKING)
}

fn valid_answer(member: i64) -> Value {
    json!({ "membershipId": member.to_string(), "valid": true })
}

#[tokio::test]
async fn a_confirmed_bank_account_makes_the_member_valid_and_the_same_notice_again_records_nothing_more()
 {
    let service = Membership::start().await;
    let member = member_who_is_not_valid(&service).await;

    let (status, answer) = service
        .send(told_by_banking(&service, &member.to_string()))
        .await;
    let after_the_first = changes_of_valid(&service, member).await;
    let (again, same) = service
        .send(told_by_banking(&service, &member.to_string()))
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, valid_answer(member));
    assert!(service.stored(member).await.unwrap().is_valid);
    assert_eq!(after_the_first, [made_valid()]);
    assert_eq!(again, StatusCode::OK, "{same}");
    assert_eq!(same, answer);
    assert_eq!(changes_of_valid(&service, member).await, [made_valid()]);
    let (_, read) = service.get(&format!("/memberships/{member}")).await;
    assert_eq!(read["valid"], true);
    assert!(service.keycloak.calls_to(Method::PUT, "").is_empty());
}

#[tokio::test]
async fn a_member_who_is_valid_already_gets_the_same_answer_and_no_change() {
    let service = Membership::start().await;
    let member = id(&service
        .sign_up("Kim", "kim@example.com", "Seoul", false)
        .await);
    let before = changes_of_valid(&service, member).await;

    let (status, answer) = service
        .send(told_by_banking(&service, &member.to_string()))
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, valid_answer(member));
    assert_eq!(changes_of_valid(&service, member).await, before);
}

#[tokio::test]
async fn a_notice_about_a_member_that_is_not_stored_answers_404() {
    let service = Membership::start().await;

    for named in ["404", "x7"] {
        let (status, answer) = service.send(told_by_banking(&service, named)).await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{named}");
        assert_refused(
            &answer,
            "MEMBERSHIP_NOT_FOUND",
            &format!("No membership has the id {named}."),
        );
    }
    assert_eq!(service.count().await, 0);
}

#[tokio::test]
async fn only_banking_service_tells_of_a_confirmed_bank_account_and_no_person_does() {
    let service = Membership::start().await;
    let member = member_who_is_not_valid(&service).await;
    let path = member.to_string();
    let unnamed = reqwest::Client::new().put(format!(
        "{}/memberships/{member}/confirmed-bank-account",
        service.service
    ));

    let (nameless, not_named) = service.send(unnamed).await;
    let mut refused = Vec::new();
    for request in [
        told(&service, &path),
        told_by_banking(&service, &path).header("x-jaypay-staff", STAFF),
        told_by_banking(&service, &path)
            .header("x-jaypay-customer-site", "true")
            .header("x-jaypay-member-id", &path),
    ] {
        refused.push(service.send(request).await);
    }

    assert_eq!(CALLER, "payment-service");
    assert_eq!(nameless, StatusCode::FORBIDDEN, "{not_named}");
    assert_eq!(not_named["error"], "SERVICE_NOT_NAMED");
    for (status, answer) in refused {
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_refused(
            &answer,
            "CONFIRMED_BANK_ACCOUNT_NOT_FOR_THIS_CALLER",
            "Only banking-service tells that the bank confirmed an account of a member.",
        );
    }
    assert!(!service.stored(member).await.unwrap().is_valid);
    assert_eq!(changes_of_valid(&service, member).await, []);
}

async fn waiting_for_the_row(service: &Membership) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_stat_activity \
         WHERE datname = current_database() AND wait_event_type = 'Lock' AND pid <> pg_backend_pid()",
    )
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_notices_at_the_same_moment_record_one_change() {
    let service = Membership::start().await;
    let member = member_who_is_not_valid(&service).await;
    let mut held = service.database.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM membership WHERE membership_id = $1 FOR UPDATE")
        .bind(member)
        .execute(&mut *held)
        .await
        .unwrap();
    let first = tokio::spawn(told_by_banking(&service, &member.to_string()).send());
    let second = tokio::spawn(told_by_banking(&service, &member.to_string()).send());
    while waiting_for_the_row(&service).await < 2 {
        assert!(
            !first.is_finished() && !second.is_finished(),
            "a notice ended before both waited for the row of the member"
        );
        sleep(Duration::from_millis(5)).await;
    }

    held.rollback().await.unwrap();
    let answers = [
        first.await.unwrap().unwrap(),
        second.await.unwrap().unwrap(),
    ];

    for answer in answers {
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(answer.json::<Value>().await.unwrap(), valid_answer(member));
    }
    assert!(service.stored(member).await.unwrap().is_valid);
    assert_eq!(changes_of_valid(&service, member).await, [made_valid()]);
}
