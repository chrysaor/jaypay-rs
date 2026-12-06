mod support;

use std::{sync::Arc, time::Duration};

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Banking, COMPANY_BANK_ACCOUNT_NUMBER, COMPANY_BANK_NAME, new_request_id};

const PAIRS: usize = 50;
const VOID: &str = "/banking/firmbanking/void";
const ACCOUNT: &str = "771";
const AMOUNT: &str = "4000";

async fn void(banking: &Banking, request_id: &str) -> (StatusCode, Value) {
    banking
        .post_json(VOID, &json!({ "requestId": request_id }).to_string())
        .await
}

async fn stored_but_never_asked(banking: &Banking, request_id: &str) {
    sqlx::query(
        "INSERT INTO bank_transfer (request_id, from_bank_name, from_bank_account_number, to_bank_name, \
         to_bank_account_number, amount, status, requested_at) \
         VALUES ($1, $2, $3, 'KB bank', $4, $5::bigint, 'PENDING', now())",
    )
    .bind(request_id)
    .bind(COMPANY_BANK_NAME)
    .bind(COMPANY_BANK_ACCOUNT_NUMBER)
    .bind(ACCOUNT)
    .bind(AMOUNT)
    .execute(banking.database.pool())
    .await
    .unwrap();
}

#[tokio::test]
async fn a_transfer_that_arrives_after_its_void_is_refused_and_the_bank_is_not_asked() {
    let banking = Banking::start().await;
    let request_id = new_request_id();

    let voided = void(&banking, &request_id).await;
    let late = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    let again = void(&banking, &request_id).await;

    assert_eq!(voided.0, StatusCode::OK, "{}", voided.1);
    assert_eq!(
        voided.1,
        json!({ "requestId": request_id, "outcome": "VOIDED" })
    );
    assert_eq!(again, voided);
    assert_eq!(late.0, StatusCode::OK, "{}", late.1);
    assert_eq!(late.1["requestId"], request_id.as_str());
    assert_eq!(late.1["transferStatus"], "FAILED");
    assert_eq!(banking.bank.reached(&request_id), 0);
    assert_eq!(banking.bank.sent(&request_id), 0);
    assert_eq!(
        banking.status_of(&request_id).await.as_deref(),
        Some("CANCELLED")
    );
    assert_eq!(banking.asks_of(&request_id).await, Some((0, false)));
}

#[tokio::test]
async fn a_transfer_the_bank_accepted_is_not_voided() {
    let banking = Banking::start().await;
    let request_id = new_request_id();
    let (_, sent) = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    assert_eq!(sent["transferStatus"], "SUCCEEDED");

    let refused = void(&banking, &request_id).await;
    let again = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;

    assert_eq!(refused.0, StatusCode::OK, "{}", refused.1);
    assert_eq!(
        refused.1,
        json!({ "requestId": request_id, "outcome": "APPLIED" })
    );
    assert_eq!(again.1["transferStatus"], "SUCCEEDED");
    assert_eq!(
        banking.status_of(&request_id).await.as_deref(),
        Some("SUCCEEDED")
    );
    assert_eq!(banking.bank.sent(&request_id), 1);
}

#[tokio::test]
async fn a_transfer_the_bank_refused_answers_a_void_as_failed_and_keeps_its_row() {
    let banking = Banking::start().await;
    let request_id = new_request_id();
    banking.bank.refuse(ACCOUNT);
    let (_, refused) = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    assert_eq!(refused["transferStatus"], "FAILED");

    let voided = void(&banking, &request_id).await;

    assert_eq!(voided.0, StatusCode::OK, "{}", voided.1);
    assert_eq!(
        voided.1,
        json!({ "requestId": request_id, "outcome": "FAILED" })
    );
    assert_eq!(
        banking.status_of(&request_id).await.as_deref(),
        Some("FAILED")
    );
}

#[tokio::test]
async fn a_transfer_the_bank_may_have_been_asked_about_is_not_voided_and_can_still_be_asked_again()
{
    let banking = Banking::start().await;
    let request_id = new_request_id();
    banking.bank.silence(ACCOUNT);
    let (unanswered, _) = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    assert_eq!(unanswered, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(banking.asks_of(&request_id).await, Some((1, true)));

    let refused = void(&banking, &request_id).await;
    banking.bank.reset();
    let asked_again = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    let after_the_answer = void(&banking, &request_id).await;

    assert_eq!(refused.0, StatusCode::OK, "{}", refused.1);
    assert_eq!(
        refused.1,
        json!({ "requestId": request_id, "outcome": "BANK_ANSWER_UNKNOWN" })
    );
    assert_eq!(asked_again.1["transferStatus"], "SUCCEEDED");
    assert_eq!(after_the_answer.1["outcome"], "APPLIED");
    assert_eq!(banking.bank.sent(&request_id), 1);
}

#[tokio::test]
async fn a_transfer_whose_lease_is_held_is_not_voided() {
    let banking = Arc::new(Banking::start().await);
    let request_id = new_request_id();
    banking.bank.hold();
    let sending = tokio::spawn({
        let (banking, request_id) = (banking.clone(), request_id.clone());
        async move { banking.transfer(&request_id, ACCOUNT, AMOUNT).await }
    });
    support::until("the bank was asked", || {
        banking.bank.reached(&request_id) == 1
    })
    .await;

    let refused = void(&banking, &request_id).await;
    banking.bank.let_go();
    let sent = sending.await.unwrap();

    assert_eq!(refused.0, StatusCode::OK, "{}", refused.1);
    assert_eq!(
        refused.1,
        json!({ "requestId": request_id, "outcome": "BANK_ANSWER_UNKNOWN" })
    );
    assert_eq!(sent.1["transferStatus"], "SUCCEEDED");
    assert_eq!(banking.bank.sent(&request_id), 1);
}

#[tokio::test]
async fn a_stored_transfer_the_bank_was_never_asked_about_is_voided_and_never_sent() {
    let banking = Banking::start().await;
    let request_id = new_request_id();
    stored_but_never_asked(&banking, &request_id).await;

    let voided = void(&banking, &request_id).await;
    let late = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;

    assert_eq!(voided.0, StatusCode::OK, "{}", voided.1);
    assert_eq!(voided.1["outcome"], "VOIDED");
    assert_eq!(late.1["transferStatus"], "FAILED", "{}", late.1);
    assert_eq!(banking.bank.reached(&request_id), 0);
    assert_eq!(
        banking.transfer_row(&request_id).await.unwrap(),
        format!(
            "CANCELLED {COMPANY_BANK_NAME} {COMPANY_BANK_ACCOUNT_NUMBER} KB bank {ACCOUNT} {AMOUNT}"
        )
    );
}

async fn a_void_and_a_transfer_at_once(banking: &Arc<Banking>, stored_before: bool) -> (i64, i64) {
    let (mut landed, mut voided) = (0, 0);
    for pair in 0..PAIRS {
        let request_id = new_request_id();
        if stored_before {
            stored_but_never_asked(banking, &request_id).await;
        }
        let transfer = {
            let (banking, request_id) = (banking.clone(), request_id.clone());
            async move { banking.transfer(&request_id, ACCOUNT, AMOUNT).await }
        };
        let voiding = {
            let (banking, request_id) = (banking.clone(), request_id.clone());
            async move { void(&banking, &request_id).await }
        };
        let (transfer, voiding) = if pair % 2 == 0 {
            let (transfer, voiding) = (tokio::spawn(transfer), tokio::spawn(voiding));
            (transfer.await.unwrap(), voiding.await.unwrap())
        } else {
            let (voiding, transfer) = (tokio::spawn(voiding), tokio::spawn(transfer));
            (transfer.await.unwrap(), voiding.await.unwrap())
        };

        let said = format!("pair {pair}: transfer {transfer:?}, void {voiding:?}");
        let sent = banking.bank.sent(&request_id);
        let stored = banking.status_of(&request_id).await;
        assert_eq!(transfer.0, StatusCode::OK, "{said}");
        assert_eq!(voiding.0, StatusCode::OK, "{said}");
        if transfer.1["transferStatus"] == "SUCCEEDED" {
            assert!(
                voiding.1["outcome"] == "APPLIED" || voiding.1["outcome"] == "BANK_ANSWER_UNKNOWN",
                "{said}"
            );
            assert_eq!(sent, 1, "{said}");
            assert_eq!(stored.as_deref(), Some("SUCCEEDED"), "{said}");
            landed += 1;
        } else {
            assert_eq!(transfer.1["transferStatus"], "FAILED", "{said}");
            assert_eq!(voiding.1["outcome"], "VOIDED", "{said}");
            assert_eq!(sent, 0, "{said}");
            assert_eq!(banking.bank.reached(&request_id), 0, "{said}");
            assert_eq!(stored.as_deref(), Some("CANCELLED"), "{said}");
            voided += 1;
        }
    }
    assert_eq!(landed + voided, i64::try_from(PAIRS).unwrap());
    assert_eq!(
        i64::try_from(banking.bank.delivered().len()).unwrap(),
        landed
    );
    (landed, voided)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_void_and_a_new_transfer_at_once_end_with_exactly_one_of_them() {
    let banking = Arc::new(Banking::start().await);
    banking.bank.slow_down(Duration::from_millis(2));

    a_void_and_a_transfer_at_once(&banking, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_void_and_the_lease_of_a_stored_transfer_at_once_end_with_exactly_one_of_them() {
    let banking = Arc::new(Banking::start().await);
    banking.bank.slow_down(Duration::from_millis(2));

    a_void_and_a_transfer_at_once(&banking, true).await;
}

#[tokio::test]
async fn a_void_without_a_usable_request_id_is_refused_and_stores_nothing() {
    let banking = Banking::start().await;

    let malformed = void(&banking, "has spaces").await;
    let missing = banking.post_json(VOID, "{}").await;

    for refused in [malformed, missing] {
        assert_eq!(refused.0, StatusCode::BAD_REQUEST, "{}", refused.1);
        assert_eq!(refused.1["error"], "INVALID_REQUEST_ID");
    }
    assert_eq!(
        banking.rows("SELECT request_id FROM bank_transfer").await,
        Vec::<String>::new()
    );
}
