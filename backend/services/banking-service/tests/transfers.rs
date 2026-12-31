mod support;

use std::{sync::Arc, time::Duration};

use reqwest::StatusCode;
use serde_json::json;
use support::{
    Banking, COMPANY_BANK_ACCOUNT_NUMBER, COMPANY_BANK_NAME, admit, assert_default_error,
    assert_refused, company_sends, new_transfer_id, transfer_body,
};
use tokio::sync::Barrier;

const CONCURRENT_REQUESTS: usize = 16;
const PATH: &str = "/banking/firmbanking/request";

#[tokio::test]
async fn a_repeated_transfer_is_sent_once_and_answers_the_first_result() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();

    for _ in 0..3 {
        assert_eq!(
            banking.transfer(&request_id, "222", "5000").await,
            (
                StatusCode::OK,
                json!({
                    "requestId": request_id,
                    "fromBankName": COMPANY_BANK_NAME,
                    "fromBankAccountNumber": COMPANY_BANK_ACCOUNT_NUMBER,
                    "toBankName": "KB bank",
                    "toBankAccountNumber": "222",
                    "moneyAmount": 5000,
                    "transferStatus": "SUCCEEDED",
                    "bankDecision": "ACCEPTED",
                    "moneyMoved": true,
                    "refusalCode": null,
                    "refusalMessage": null,
                })
            )
        );
    }

    assert_eq!(banking.bank.sent(&request_id), 1);
    assert_eq!(
        banking.transfer_row(&request_id).await.unwrap(),
        format!("SUCCEEDED {COMPANY_BANK_NAME} {COMPANY_BANK_ACCOUNT_NUMBER} KB bank 222 5000")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_copies_of_one_transfer_send_it_once() {
    let banking = Arc::new(Banking::start().await);
    banking.bank.slow_down(Duration::from_millis(50));
    let request_id = Arc::new(new_transfer_id());
    let start = Arc::new(Barrier::new(CONCURRENT_REQUESTS));

    let copies: Vec<_> = (0..CONCURRENT_REQUESTS)
        .map(|_| {
            let (banking, request_id, start) = (banking.clone(), request_id.clone(), start.clone());
            tokio::spawn(async move {
                start.wait().await;
                banking.transfer(&request_id, "333", "7000").await
            })
        })
        .collect();
    let mut answers = Vec::new();
    for copy in copies {
        answers.push(copy.await.unwrap());
    }

    for (status, answer) in answers {
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["transferStatus"], "SUCCEEDED");
    }
    assert_eq!(banking.bank.sent(&request_id), 1);
    assert_eq!(banking.bank.asked(&request_id), 1);
}

#[tokio::test]
async fn a_request_id_reused_for_a_different_transfer_is_refused_and_not_sent() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    assert_eq!(
        banking.transfer(&request_id, "444", "1000").await.0,
        StatusCode::OK
    );

    for (account, amount) in [("444", "1001"), ("445", "1000")] {
        let (status, _) = banking.transfer(&request_id, account, amount).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    }
    assert_eq!(
        banking.transfer_row(&request_id).await.unwrap(),
        format!("SUCCEEDED {COMPANY_BANK_NAME} {COMPANY_BANK_ACCOUNT_NUMBER} KB bank 444 1000")
    );

    assert_eq!(banking.bank.sent(&request_id), 1);
}

#[tokio::test]
async fn a_transfer_the_bank_did_not_answer_is_asked_again_under_the_same_id_and_lands_once() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.silence("555");

    let (status, answer) = banking.transfer(&request_id, "555", "3000").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_refused(
        &answer,
        "TRANSFER_NOT_CONFIRMED",
        "The bank did not confirm the transfer. Send the same request again.",
    );
    assert_eq!(
        banking.transfer(&request_id, "555", "3000").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        banking
            .transfer_row(&request_id)
            .await
            .unwrap()
            .split(' ')
            .next(),
        Some("PENDING")
    );

    banking.bank.reset();
    let (status, answer) = banking.transfer(&request_id, "555", "3000").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["transferStatus"], "SUCCEEDED");
    assert_eq!(
        banking.transfer(&request_id, "555", "3000").await.0,
        StatusCode::OK
    );

    assert_eq!(banking.bank.asked(&request_id), 3);
    assert_eq!(banking.bank.sent(&request_id), 1);
}

#[tokio::test]
async fn a_refused_transfer_stays_refused_without_asking_the_bank_again() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.refuse("666");

    let (status, answer) = banking.transfer(&request_id, "666", "3000").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["transferStatus"], "FAILED");
    banking.bank.reset();
    let (status, answer) = banking.transfer(&request_id, "666", "3000").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["transferStatus"], "FAILED");

    assert_eq!(banking.bank.asked(&request_id), 1);
    assert_eq!(banking.bank.sent(&request_id), 0);
}

#[tokio::test]
async fn a_transfer_leaves_the_company_account_whatever_source_the_caller_names() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();

    let (status, answer) = banking
        .post_json(
            PATH,
            &json!({
                "requestId": request_id,
                "fromBankName": "jaypay",
                "fromBankAccountNumber": "111-222-333",
                "toBankName": "KB bank",
                "toBankAccountNumber": "778",
                "moneyAmount": 2000,
            })
            .to_string(),
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["fromBankName"], COMPANY_BANK_NAME);
    assert_eq!(answer["fromBankAccountNumber"], COMPANY_BANK_ACCOUNT_NUMBER);
    assert_eq!(
        banking.bank.delivered(),
        [company_sends(&request_id, "KB bank", "778", 2000)]
    );
}

#[tokio::test]
async fn a_transfer_stored_with_another_source_account_is_answered_as_a_repeat_of_the_same_request()
{
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    sqlx::query(
        "INSERT INTO bank_transfer (request_id, from_bank_name, from_bank_account_number, to_bank_name, \
         to_bank_account_number, amount, status, requested_at) VALUES ($1, 'jaypay', 'an-older-company-account', \
         'KB bank', '779', 2000, 'SUCCEEDED', now())",
    )
    .bind(&request_id)
    .execute(banking.database.pool())
    .await
    .unwrap();
    admit(&banking.database, &request_id, "KB bank", "779", "2000").await;

    let (status, answer) = banking.transfer(&request_id, "779", "2000").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["transferStatus"], "SUCCEEDED");
    assert_eq!(answer["fromBankAccountNumber"], "an-older-company-account");
    assert_eq!(
        banking.transfer(&request_id, "779", "2001").await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );

    assert_eq!(banking.bank.asked(&request_id), 0);
}

#[tokio::test]
async fn refuses_an_amount_outside_one_won_to_the_limit() {
    let banking = Banking::start().await;

    for amount in ["0", "-1", "10000001", "1.5", "1.0", "1e2", "null"] {
        let request_id = new_transfer_id();
        let (status, answer) = banking.transfer(&request_id, "777", amount).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{amount}");
        assert_refused(
            &answer,
            "INVALID_AMOUNT",
            "Send a moneyAmount that is a whole number from 1 to 10000000.",
        );
        assert_eq!(banking.bank.asked(&request_id), 0);
    }
}

#[tokio::test]
async fn refuses_an_amount_that_is_not_a_json_number() {
    let banking = Banking::start().await;

    for amount in ["\"\"", "\"100\"", "\" 1e2 \"", "\"+7\"", "true", "[100]"] {
        let request_id = new_transfer_id();
        let (status, answer) = banking.transfer(&request_id, "777", amount).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{amount}");
        assert_refused(
            &answer,
            "INVALID_REQUEST",
            "Send a JSON body with requestId, both bank accounts and moneyAmount.",
        );
        assert_eq!(banking.bank.asked(&request_id), 0);
    }
}

#[tokio::test]
async fn takes_an_amount_that_is_a_json_integer_within_the_limit() {
    let banking = Banking::start().await;

    for (amount, read) in [("1", 1), ("100", 100), ("10000000", 10_000_000)] {
        let (status, answer) = banking.transfer(&new_transfer_id(), "777", amount).await;
        assert_eq!(status, StatusCode::OK, "{amount}: {answer}");
        assert_eq!(answer["moneyAmount"], read, "{amount}");
    }
}

#[tokio::test]
async fn refuses_a_malformed_request_id() {
    let banking = Banking::start().await;

    for request_id in [
        "",
        "has space",
        "an-id-that-is-far-too-long-to-be-a-request-id-because-it-runs-past-64",
    ] {
        let (status, answer) = banking.transfer(request_id, "777", "1000").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{request_id}");
        assert_refused(
            &answer,
            "INVALID_REQUEST_ID",
            "Send a requestId of 1 to 64 letters, digits, '-' or '_'.",
        );
    }
}

#[tokio::test]
async fn refuses_a_transfer_without_the_receiving_account() {
    let banking = Banking::start().await;

    for body in [
        json!({ "requestId": "a1", "toBankName": " ", "toBankAccountNumber": "1", "moneyAmount": 1 }),
        json!({ "requestId": "a1", "toBankName": "KB", "moneyAmount": 1 }),
    ] {
        let (status, answer) = banking.post_json(PATH, &body.to_string()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_refused(
            &answer,
            "INVALID_BANK_ACCOUNT",
            "Send the bank name and account number of the receiving account.",
        );
    }
}

#[tokio::test]
async fn answers_a_body_it_cannot_read_with_invalid_request_and_another_media_type_with_415() {
    let banking = Banking::start().await;

    for body in [
        "",
        "null",
        "[]",
        "{\"moneyAmount\":true}",
        "{\"moneyAmount\":\"NaN\"}",
        "{\"requestId\":[1]}",
    ] {
        let (status, answer) = banking.post_json(PATH, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_refused(
            &answer,
            "INVALID_REQUEST",
            "Send a JSON body with requestId, both bank accounts and moneyAmount.",
        );
    }
    let (status, answer) = banking
        .send(
            banking
                .client()
                .post(format!("{}{PATH}", banking.service))
                .header("content-type", "text/plain")
                .body(transfer_body("a1", "1", "1")),
        )
        .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_default_error(&answer, 415, "Unsupported Media Type", PATH);
}
