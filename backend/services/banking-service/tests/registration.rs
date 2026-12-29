mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Banking, Notices, Reply, assert_default_error, assert_refused, logged, new_request_id,
    registration,
};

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
        .post_json("/banking/account/register", &registration("1", "100-1"))
        .await;

    assert_eq!(status, StatusCode::OK);
    assert!(is_uuid(&answer["aggregateIdentifier"]), "{answer}");
    let current_since = answer["currentSince"].as_str().map(|since| {
        time::OffsetDateTime::parse(since, &time::format_description::well_known::Rfc3339)
    });
    assert!(matches!(current_since, Some(Ok(_))), "{answer}");
    assert_eq!(
        answer,
        json!({
            "registeredBankAccountId": "1",
            "membershipId": "1",
            "bankName": "KB bank",
            "bankAccountNumber": "100-1",
            "currentSince": answer["currentSince"],
            "linkedStatusIsValid": true,
            "aggregateIdentifier": answer["aggregateIdentifier"],
        })
    );
    assert_eq!(
        banking.get("/banking/account/1").await,
        (StatusCode::OK, answer)
    );
    assert_eq!(banking.members.asked(), ["1", "1"]);
    assert_eq!(banking.members.told(), ["1"]);
}

const NOT_VALID_YET: &str = "MEMBER_NOT_VALID_YET";
const NOT_VALID_YET_MESSAGE: &str =
    "The bank account is registered, and the member is not valid yet. Send the same request again.";

async fn changes(banking: &Banking) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM bank_account_change")
        .fetch_one(banking.database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn the_registration_of_a_member_who_is_not_valid_is_stored_and_makes_the_member_valid() {
    let banking = Banking::start().await;
    banking.members.answer("3", Reply::member(false));

    let (status, answer) = banking
        .post_json("/banking/account/register", &registration("3", "100-3"))
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["membershipId"], "3");
    assert_eq!(answer["bankAccountNumber"], "100-3");
    assert_eq!(answer["linkedStatusIsValid"], true);
    assert_eq!(count(&banking).await, 1);
    assert_eq!(banking.members.told(), ["3"]);
    assert!(banking.members.is_valid("3"));
    assert_eq!(banking.members.asked(), ["3", "3"]);
}

#[tokio::test]
async fn a_registration_whose_notice_fails_is_stored_answers_503_and_its_repeat_stores_nothing_more()
 {
    let banking = Banking::start().await;
    banking.members.answer("3", Reply::member(false));
    banking.members.notices(Notices::Refused);

    let ((status, answer), log) =
        logged(banking.post_json("/banking/account/register", &registration("3", "100-3"))).await;
    let stored = (count(&banking).await, changes(&banking).await);
    let (again, same) = banking
        .post_json("/banking/account/register", &registration("3", "100-3"))
        .await;
    let stored_after_the_repeat = (count(&banking).await, changes(&banking).await);
    banking.members.notices(Notices::Taken);
    let (at_last, account) = banking
        .post_json("/banking/account/register", &registration("3", "100-3"))
        .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_refused(&answer, NOT_VALID_YET, NOT_VALID_YET_MESSAGE);
    let log = log.text();
    assert!(
        log.contains("WARN") && log.contains("membership-service did not take the notice"),
        "{log}"
    );
    assert!(!log.contains("100-3"), "{log}");
    assert_eq!(stored, (1, 1));
    assert_eq!(again, StatusCode::SERVICE_UNAVAILABLE, "{same}");
    assert_refused(&same, NOT_VALID_YET, NOT_VALID_YET_MESSAGE);
    assert_eq!(stored_after_the_repeat, (1, 1));
    assert_eq!(at_last, StatusCode::OK, "{account}");
    assert_eq!(account["registeredBankAccountId"], "1");
    assert_eq!((count(&banking).await, changes(&banking).await), (1, 1));
    assert!(banking.members.is_valid("3"));
    assert_eq!(
        banking.get("/banking/account/3").await,
        (StatusCode::OK, account)
    );
}

#[tokio::test]
async fn another_account_of_the_same_member_and_the_first_one_again_after_it_are_each_stored() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));

    for (account, id) in [
        ("100-1", "1"),
        ("100-2", "2"),
        ("100-1", "3"),
        ("100-1", "3"),
    ] {
        let (status, answer) = banking
            .post_json("/banking/account/register", &registration("1", account))
            .await;
        assert_eq!(status, StatusCode::OK, "{account}: {answer}");
        assert_eq!(answer["registeredBankAccountId"], id, "{account}");
    }
    assert_eq!((count(&banking).await, changes(&banking).await), (3, 3));
}

#[tokio::test]
async fn a_membership_service_of_0_22_0_that_knows_no_notice_registers_the_account_of_a_valid_member()
 {
    let banking = Banking::start().await;
    banking.members.notices(Notices::UnknownAsIn0_22_0);
    banking.members.answer("1", Reply::member(true));
    banking.members.answer("3", Reply::member(false));

    let (status, answer) = banking
        .post_json("/banking/account/register", &registration("1", "100-1"))
        .await;
    let (not_valid, refused) = banking
        .post_json("/banking/account/register", &registration("3", "100-3"))
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(not_valid, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_refused(&refused, NOT_VALID_YET, NOT_VALID_YET_MESSAGE);
    assert_eq!(count(&banking).await, 2);
}

#[tokio::test]
async fn a_notice_that_was_taken_and_whose_answer_was_lost_still_answers_the_registration_200() {
    let banking = Banking::start().await;
    banking.members.answer("3", Reply::member(false));
    banking.members.notices(Notices::TakenWithoutAnAnswer);

    let (status, answer) = banking
        .post_json("/banking/account/register", &registration("3", "100-3"))
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(count(&banking).await, 1);
}

#[tokio::test]
async fn a_member_who_cannot_be_read_after_the_store_answers_503_and_the_account_stays() {
    let banking = Banking::start().await;
    banking.members.answer("3", Reply::member(false));
    banking.members.notices(Notices::TakenThenUnreadable);

    let (status, answer) = banking
        .post_json("/banking/account/register", &registration("3", "100-3"))
        .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_refused(&answer, NOT_VALID_YET, NOT_VALID_YET_MESSAGE);
    assert_eq!(count(&banking).await, 1);
}

fn current_since(answer: &Value) -> time::OffsetDateTime {
    time::OffsetDateTime::parse(
        answer["currentSince"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap()
}

#[tokio::test]
async fn an_account_is_current_since_the_member_changed_to_it_and_not_since_a_repeat_of_it() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    let mut since = Vec::new();
    for account in ["100-1", "100-2", "100-2", "100-1"] {
        let (status, answer) = banking
            .post_json("/banking/account/register", &registration("1", account))
            .await;
        assert_eq!(status, StatusCode::OK, "{account}: {answer}");
        assert_eq!(
            banking.get("/banking/account/1").await.1["currentSince"],
            answer["currentSince"],
            "{account}"
        );
        since.push(current_since(&answer));
    }

    assert!(since[0] < since[1], "{since:?}");
    assert_eq!(since[1], since[2]);
    assert!(since[2] < since[3], "{since:?}");
}

#[tokio::test]
async fn answers_the_latest_account_of_a_member_and_says_when_a_member_has_none() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    banking
        .post_json("/banking/account/register", &registration("1", "100-1"))
        .await;
    banking
        .post_json("/banking/account/register", &registration("1", "100-2"))
        .await;

    let (status, answer) = banking.get("/banking/account/1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["registeredBankAccountId"], "2");
    assert_eq!(answer["bankAccountNumber"], "100-2");
    assert_eq!(answer["linkedStatusIsValid"], true);

    let (status, answer) = banking.get("/banking/account/2").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_refused(
        &answer,
        "BANK_ACCOUNT_NOT_FOUND",
        "No bank account is registered for the member 2.",
    );
}

#[tokio::test]
async fn refuses_the_account_of_a_member_who_is_not_found_and_registers_nothing() {
    let banking = Banking::start().await;

    let (status, answer) = banking
        .post_json("/banking/account/register", &registration("404", "100-1"))
        .await;

    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    assert_refused(
        &answer,
        "MEMBERSHIP_NOT_FOUND",
        "No membership has the id 404.",
    );
    assert_eq!(count(&banking).await, 0);
    assert!(banking.members.told().is_empty());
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
            &registration(membership_id, "100-1"),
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
            &registration("1", "100-1"),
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
                &registration("1", "100-1"),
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
async fn a_post_to_the_registration_that_checked_nothing_registers_nothing() {
    let banking = Banking::start().await;

    let response = banking
        .client()
        .post(format!("{}/banking/account/register-eda", banking.service))
        .header("content-type", "application/json")
        .body(registration("9", "100-9"))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    let (status, _) = banking.get("/banking/account/9").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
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

    for path in ["/banking/account/register", "/banking/info"] {
        for body in ["", "null", "[]", "{\"bankName\":{}}"] {
            let (status, answer) = banking.post_json(path, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {body}");
            assert_default_error(&answer, 400, "Bad Request", path);
        }
    }
    assert_eq!(count(&banking).await, 0);
}

#[tokio::test]
async fn refuses_a_check_that_names_no_account() {
    let banking = Banking::start().await;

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

async fn checked(banking: &Banking, bank_account_number: &str) -> (StatusCode, Value) {
    banking
        .post_json(
            "/banking/info",
            &json!({ "bankName": "KB bank", "bankAccountNumber": bank_account_number }).to_string(),
        )
        .await
}

#[tokio::test]
async fn the_bank_and_not_the_request_says_whether_an_account_is_valid() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));

    for (number, valid) in [
        ("100-1", "true"),
        ("100-2", "false"),
        ("100-3", "\"maybe\""),
        ("100-4", "1"),
        ("100-5", "null"),
    ] {
        let body = format!(
            r#"{{"membershipId":"1","bankName":"KB bank","bankAccountNumber":"{number}","valid":{valid}}}"#
        );
        let (status, answer) = banking.post_json("/banking/account/register", &body).await;
        assert_eq!(status, StatusCode::OK, "{body}: {answer}");
        assert_eq!(answer["linkedStatusIsValid"], true, "{body}");
    }
    let (status, answer) = banking
        .post_json("/banking/account/register", &registration("1", "100-6"))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["linkedStatusIsValid"], true);
    assert_eq!(
        banking
            .rows("SELECT DISTINCT linked_status_is_valid::text FROM registered_bank_account")
            .await,
        ["true"]
    );
}

#[tokio::test]
async fn refuses_an_account_the_bank_refuses_names_the_reason_and_registers_nothing() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));

    for (suffix, error, message, reason) in [
        (
            "-refused-no-such-account",
            "BANK_ACCOUNT_UNKNOWN_TO_THE_BANK",
            "The bank knows no account with this bank name and account number, so nothing was registered.",
            "NO_SUCH_ACCOUNT",
        ),
        (
            "-refused-account-suspended",
            "BANK_ACCOUNT_SUSPENDED",
            "The bank has suspended this account, so nothing was registered.",
            "ACCOUNT_SUSPENDED",
        ),
        (
            "-refused-holder-mismatch",
            "BANK_ACCOUNT_HOLDER_MISMATCH",
            "The bank says that someone else holds this account, so nothing was registered.",
            "HOLDER_MISMATCH",
        ),
    ] {
        let number = format!("100-1{suffix}");
        let (status, answer) = banking
            .post_json("/banking/account/register", &registration("1", &number))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{number}: {answer}");
        assert_refused(&answer, error, message);
        assert_eq!(
            checked(&banking, &number).await,
            (
                StatusCode::OK,
                json!({
                    "bankName": "KB bank",
                    "bankAccountNumber": number,
                    "valid": false,
                    "refusalCode": reason,
                })
            )
        );
        let (status, sent) = banking.transfer(&new_request_id(), &number, "700").await;
        assert_eq!(status, StatusCode::OK, "{number}: {sent}");
        assert_eq!(sent["refusalCode"], reason, "{number}");
    }
    assert_eq!(count(&banking).await, 0);
}

#[tokio::test]
async fn registers_an_account_that_only_a_transfer_finds_out_about() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));

    for suffix in [
        "",
        "-refused",
        "-refused-limit-exceeded",
        "-refused-bank-error",
        "-refused-other",
        "-refused-moved",
        "-processing",
        "-uncancellable",
        "-pays-late",
        "-suspended-later",
    ] {
        let number = format!("100-1{suffix}");
        assert_eq!(
            checked(&banking, &number).await,
            (
                StatusCode::OK,
                json!({
                    "bankName": "KB bank",
                    "bankAccountNumber": number,
                    "valid": true,
                    "refusalCode": null,
                })
            )
        );
        let (status, answer) = banking
            .post_json("/banking/account/register", &registration("1", &number))
            .await;
        assert_eq!(status, StatusCode::OK, "{number}: {answer}");
        assert_eq!(answer["linkedStatusIsValid"], true, "{number}");
    }
    assert_eq!(count(&banking).await, 10);
}

#[tokio::test]
async fn an_account_the_bank_suspended_after_the_check_is_registered_and_its_transfer_is_refused() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    let number = "100-1-suspended-later";

    let (status, answer) = banking
        .post_json("/banking/account/register", &registration("1", number))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let (status, sent) = banking.transfer(&new_request_id(), number, "700").await;
    assert_eq!(status, StatusCode::OK, "{sent}");
    assert_eq!(sent["transferStatus"], "FAILED");
    assert_eq!(sent["refusalCode"], "ACCOUNT_SUSPENDED");
    assert_eq!(sent["moneyMoved"], false);
}

#[tokio::test]
async fn refuses_the_company_account_before_it_asks_about_the_member() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));

    let (status, answer) = banking
        .post_json(
            "/banking/account/register",
            &registration("1", support::COMPANY_BANK_ACCOUNT_NUMBER),
        )
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_refused(
        &answer,
        "INVALID_BANK_ACCOUNT",
        "The member's account cannot be the company account of JayPay.",
    );
    assert!(banking.members.asked().is_empty());
    assert_eq!(count(&banking).await, 0);
    assert_eq!(
        checked(&banking, support::COMPANY_BANK_ACCOUNT_NUMBER).await,
        (
            StatusCode::OK,
            json!({
                "bankName": "KB bank",
                "bankAccountNumber": support::COMPANY_BANK_ACCOUNT_NUMBER,
                "valid": false,
                "refusalCode": "COMPANY_ACCOUNT",
            })
        )
    );
}

#[tokio::test]
async fn a_check_the_bank_did_not_answer_registers_nothing_and_is_asked_again() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    let message =
        "The bank account could not be checked, so nothing changed. Send the same request again.";
    banking.bank.leave_checks_unanswered("100-1");

    let (status, answer) = banking
        .post_json("/banking/account/register", &registration("1", "100-1"))
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_refused(&answer, "BANK_ACCOUNT_NOT_CONFIRMED", message);
    let (status, answer) = checked(&banking, "100-1").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_refused(&answer, "BANK_ACCOUNT_NOT_CONFIRMED", message);
    assert_eq!(count(&banking).await, 0);

    banking.bank.reset();
    let (status, answer) = banking
        .post_json("/banking/account/register", &registration("1", "100-1"))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(count(&banking).await, 1);

    let (status, answer) = banking
        .post_json(
            "/banking/account/register",
            &registration("1", "100-2-check-unanswered"),
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_refused(&answer, "BANK_ACCOUNT_NOT_CONFIRMED", message);
    assert_eq!(count(&banking).await, 1);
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
        .post_json("/banking/account/register", &registration("1", "100-1"))
        .await;

    assert_eq!(answer["registeredBankAccountId"], "52");
}
