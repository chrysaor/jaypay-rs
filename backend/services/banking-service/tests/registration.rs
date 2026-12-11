mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Banking, Reply, assert_default_error, assert_refused, logged, registration};

const NOT_CONFIRMED: &str = "MEMBERSHIP_NOT_CONFIRMED";
const NOT_CONFIRMED_MESSAGE: &str =
    "The member could not be checked, so nothing was registered. Send the same request again.";

async fn count(banking: &Banking) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM registered_bank_account")
        .fetch_one(banking.database.pool())
        .await
        .unwrap()
}

fn is_uuid(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| uuid::Uuid::parse_str(text).is_ok())
}

#[tokio::test]
async fn registers_the_account_of_a_valid_member_and_answers_it() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));

    let (status, answer) = banking
        .post_json(
            "/banking/account/register",
            &registration("1", "100-1", true),
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert!(is_uuid(&answer["aggregateIdentifier"]), "{answer}");
    assert_eq!(
        answer,
        json!({
            "registeredBankAccountId": "1",
            "membershipId": "1",
            "bankName": "KB bank",
            "bankAccountNumber": "100-1",
            "linkedStatusIsValid": true,
            "aggregateIdentifier": answer["aggregateIdentifier"],
        })
    );
    assert_eq!(
        banking.get("/banking/account/1").await,
        (StatusCode::OK, answer)
    );
    assert_eq!(banking.members.asked(), ["1"]);
}

#[tokio::test]
async fn answers_the_latest_account_of_a_member_and_says_when_a_member_has_none() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    banking
        .post_json(
            "/banking/account/register",
            &registration("1", "100-1", true),
        )
        .await;
    banking
        .post_json(
            "/banking/account/register",
            &registration("1", "100-2", false),
        )
        .await;

    let (status, answer) = banking.get("/banking/account/1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["registeredBankAccountId"], "2");
    assert_eq!(answer["bankAccountNumber"], "100-2");
    assert_eq!(answer["linkedStatusIsValid"], false);

    let (status, answer) = banking.get("/banking/account/2").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_refused(
        &answer,
        "BANK_ACCOUNT_NOT_FOUND",
        "No bank account is registered for the member 2.",
    );
}

#[tokio::test]
async fn refuses_the_account_of_a_member_who_is_not_valid_or_not_found_and_registers_nothing() {
    let banking = Banking::start().await;
    banking.members.answer("3", Reply::member(false));

    for (membership_id, expected, error, message) in [
        (
            "3",
            StatusCode::CONFLICT,
            "MEMBERSHIP_NOT_VALID",
            "The member is not valid, so nothing was registered.",
        ),
        (
            "404",
            StatusCode::NOT_FOUND,
            "MEMBERSHIP_NOT_FOUND",
            "No membership has the id 404.",
        ),
    ] {
        let (status, answer) = banking
            .post_json(
                "/banking/account/register",
                &registration(membership_id, "100-1", true),
            )
            .await;
        assert_eq!(status, expected, "{membership_id}: {answer}");
        assert_refused(&answer, error, message);
    }
    assert_eq!(count(&banking).await, 0);
}

#[tokio::test]
async fn registers_nothing_and_asks_for_the_request_again_when_the_member_could_not_be_checked() {
    let banking = Banking::start().await;
    banking.members.answer("5", Reply::with(500, "{}"));
    banking
        .members
        .answer("6", Reply::member(true).late(Duration::from_secs(3)));
    banking.members.answer("7", Reply::with(200, ""));
    banking.members.answer("8", Reply::with(200, "not json"));

    for membership_id in ["5", "6", "7", "8"] {
        let ((status, answer), log) = logged(banking.post_json(
            "/banking/account/register",
            &registration(membership_id, "100-1", true),
        ))
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{membership_id}");
        assert_refused(&answer, NOT_CONFIRMED, NOT_CONFIRMED_MESSAGE);
        let log = log.text();
        assert!(
            log.contains("WARN") && log.contains("membership-service did not"),
            "{log}"
        );
        assert!(!log.contains("100-1"), "{log}");
    }
    assert_eq!(count(&banking).await, 0);
}

#[tokio::test]
async fn refuses_a_registration_that_lacks_a_field_before_it_asks_about_the_member() {
    let banking = Banking::start().await;
    banking.members.answer("12", Reply::member(true));

    for (body, error, message) in [
        (
            r#"{"bankName":"KB","bankAccountNumber":"1","valid":true}"#,
            "INVALID_MEMBERSHIP_ID",
            "Send the membershipId as a member number.",
        ),
        (
            r#"{"membershipId":"x12","bankName":"KB","bankAccountNumber":"1","valid":true}"#,
            "INVALID_MEMBERSHIP_ID",
            "Send the membershipId as a member number.",
        ),
        (
            r#"{"membershipId":"12","bankName":" ","bankAccountNumber":"1","valid":true}"#,
            "INVALID_BANK_ACCOUNT",
            "Send the bank name and account number of the member's account.",
        ),
        (
            r#"{"membershipId":"12","bankName":"KB","valid":true}"#,
            "INVALID_BANK_ACCOUNT",
            "Send the bank name and account number of the member's account.",
        ),
        (
            r#"{"membershipId":"12","bankName":"KB","bankAccountNumber":"1","isValid":true}"#,
            "VALID_REQUIRED",
            "Send valid as true or false.",
        ),
    ] {
        let (status, answer) = banking.post_json("/banking/account/register", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_refused(&answer, error, message);
    }
    assert!(banking.members.asked().is_empty());
    assert_eq!(count(&banking).await, 0);
}

#[tokio::test]
async fn the_customer_site_registers_and_reads_only_the_account_of_the_member_signed_in() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));

    let (status, answer) = banking
        .post_as(
            "/banking/account/register",
            &registration("1", "100-1", true),
            "2",
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_refused(
        &answer,
        "NOT_YOUR_MEMBERSHIP",
        "You are signed in as another member.",
    );
    assert!(banking.members.asked().is_empty());

    assert_eq!(
        banking
            .post_as(
                "/banking/account/register",
                &registration("1", "100-1", true),
                "1"
            )
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        banking.get_as("/banking/account/1", "1").await.0,
        StatusCode::OK
    );
    assert_eq!(
        banking.get_as("/banking/account/1", "2").await.0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn the_event_registration_stores_the_account_without_asking_about_the_member() {
    let banking = Banking::start().await;

    let response = banking
        .client()
        .post(format!("{}/banking/account/register-eda", banking.service))
        .header("content-type", "application/json")
        .body(registration("9", "100-9", true))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.unwrap(), "");
    assert!(banking.members.asked().is_empty());
    let (status, answer) = banking.get("/banking/account/9").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["bankAccountNumber"], "100-9");
    assert!(is_uuid(&answer["aggregateIdentifier"]), "{answer}");
}

#[tokio::test]
async fn reads_a_field_of_a_registration_only_in_its_own_json_type() {
    let banking = Banking::start().await;
    banking.members.answer("12", Reply::member(true));
    let path = "/banking/account/register";

    for refused in [
        r#"{"membershipId":12,"bankName":"KB","bankAccountNumber":"1","valid":true}"#,
        r#"{"membershipId":"12","bankName":true,"bankAccountNumber":"1","valid":true}"#,
        r#"{"membershipId":"12","bankName":"KB","bankAccountNumber":1.50,"valid":true}"#,
        r#"{"membershipId":"12","bankName":"KB","bankAccountNumber":"1","valid":"TRUE"}"#,
        r#"{"membershipId":"12","bankName":"KB","bankAccountNumber":"1","valid":1}"#,
    ] {
        let (status, answer) = banking.post_json(path, refused).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}: {answer}");
        assert_default_error(&answer, 400, "Bad Request", path);
    }

    let (status, answer) = banking
        .post_json(
            path,
            r#"{"membershipId":"12","bankName":"KB","bankAccountNumber":"1","valid":true,"unknown":[1]}"#,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["membershipId"], "12");
    assert_eq!(answer["linkedStatusIsValid"], true);
}

#[tokio::test]
async fn answers_a_body_it_cannot_read_with_the_spring_default_error() {
    let banking = Banking::start().await;

    for path in [
        "/banking/account/register",
        "/banking/account/register-eda",
        "/banking/info",
    ] {
        for body in [
            "",
            "null",
            "[]",
            "{\"bankName\":{}}",
            "{\"valid\":\"maybe\"}",
        ] {
            if path == "/banking/info" && body.contains("valid") {
                continue;
            }
            let (status, answer) = banking.post_json(path, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {body}");
            assert_default_error(&answer, 400, "Bad Request", path);
        }
    }
    assert_eq!(count(&banking).await, 0);
}

#[tokio::test]
async fn answers_every_account_as_valid_at_the_pretend_bank_and_refuses_a_check_without_one() {
    let banking = Banking::start().await;

    assert_eq!(
        banking
            .post_json(
                "/banking/info",
                r#"{"bankName":"KB","bankAccountNumber":"1-2"}"#
            )
            .await,
        (
            StatusCode::OK,
            json!({ "bankName": "KB", "bankAccountNumber": "1-2", "valid": true })
        )
    );
    for body in [
        "{}",
        r#"{"bankName":"KB"}"#,
        r#"{"bankName":"KB","bankAccountNumber":" "}"#,
    ] {
        let (status, answer) = banking.post_json("/banking/info", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_refused(
            &answer,
            "INVALID_BANK_ACCOUNT",
            "Send the bank name and account number of the checked account.",
        );
    }
}

#[tokio::test]
async fn new_accounts_take_ids_in_blocks_of_fifty_after_the_ids_already_taken() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    sqlx::query(
        "SELECT nextval('registered_bank_account_seq'), nextval('registered_bank_account_seq')",
    )
    .execute(banking.database.pool())
    .await
    .unwrap();

    let (_, answer) = banking
        .post_json(
            "/banking/account/register",
            &registration("1", "100-1", true),
        )
        .await;

    assert_eq!(answer["registeredBankAccountId"], "52");
}
