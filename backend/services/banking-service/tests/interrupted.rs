mod support;

use std::{sync::Arc, time::Duration};

use banking_service::application::SendTiming;
use reqwest::StatusCode;
use serde_json::json;
use support::{
    Banking, COMPANY_BANK_ACCOUNT_NUMBER, COMPANY_BANK_NAME, new_request_id, new_transfer_id,
    transfer_body, until,
};

const PATIENCE_OF_THE_CALLER: Duration = Duration::from_millis(200);
const TRANSFER: &str = "/banking/firmbanking/request";
const CHARGE: &str = "/banking/firmbanking/recharge";
const ROLL_BACK: &str = "/banking/firmbanking/recharge/rollback";

fn charge_body(recharge_id: &str, account: &str) -> String {
    json!({
        "rechargeRequestId": recharge_id,
        "fromBankName": "Woori bank",
        "fromBankAccountNumber": account,
        "moneyAmount": 3000,
    })
    .to_string()
}

async fn the_caller_gives_up_while_the_bank_is_held(
    banking: &Banking,
    path: &str,
    body: String,
    request_id: &str,
) {
    banking.bank.hold();
    banking
        .gives_up_on(path, body, PATIENCE_OF_THE_CALLER)
        .await;
    until("banking-service saw its caller leave", || {
        banking.callers_left() == 1
    })
    .await;
    until("the bank was asked", || {
        banking.bank.reached(request_id) == 1
    })
    .await;
    assert_eq!(
        banking.bank.left(request_id),
        0,
        "the call to the bank was dropped with its caller"
    );
    assert_eq!(
        banking.status_of(request_id).await.as_deref(),
        Some("PENDING")
    );
    assert_eq!(banking.sending(request_id).await, Some(true));
    banking.bank.let_go();
}

#[tokio::test]
async fn a_transfer_whose_caller_gave_up_before_the_bank_answered_stores_the_answer_and_its_repeat_does_not_ask_again()
 {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    let succeeded =
        format!("SUCCEEDED {COMPANY_BANK_NAME} {COMPANY_BANK_ACCOUNT_NUMBER} KB bank 561 3000");

    the_caller_gives_up_while_the_bank_is_held(
        &banking,
        TRANSFER,
        transfer_body(&request_id, "561", "3000"),
        &request_id,
    )
    .await;
    banking.stores(&request_id, "SUCCEEDED").await;

    assert_eq!(
        banking.transfer_row(&request_id).await.as_deref(),
        Some(succeeded.as_str())
    );
    assert_eq!(banking.sending(&request_id).await, None);
    let (status, answer) = banking.transfer(&request_id, "561", "3000").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["transferStatus"], "SUCCEEDED");
    assert_eq!(banking.asks_of(&request_id).await, Some((1, true)));
    assert_eq!(banking.bank.reached(&request_id), 1);
    assert_eq!(banking.bank.sent(&request_id), 1);
}

#[tokio::test]
async fn a_transfer_the_bank_refused_after_its_caller_gave_up_stores_the_refusal() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.refuse("566");

    the_caller_gives_up_while_the_bank_is_held(
        &banking,
        TRANSFER,
        transfer_body(&request_id, "566", "3000"),
        &request_id,
    )
    .await;
    banking.stores(&request_id, "FAILED").await;

    let (status, answer) = banking.transfer(&request_id, "566", "3000").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["transferStatus"], "FAILED");
    assert_eq!(banking.asks_of(&request_id).await, Some((1, true)));
    assert_eq!(banking.bank.reached(&request_id), 1);
    assert_eq!(banking.bank.sent(&request_id), 0);
}

#[tokio::test]
async fn a_charge_whose_caller_gave_up_before_the_bank_answered_stores_the_answer_and_lands_once() {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    let charge_id = format!("recharge-{recharge_id}");

    the_caller_gives_up_while_the_bank_is_held(
        &banking,
        CHARGE,
        charge_body(&recharge_id, "562"),
        &charge_id,
    )
    .await;
    banking.stores(&charge_id, "SUCCEEDED").await;

    let (status, answer) = banking.charge(&recharge_id, "562", 3000).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["status"], 0);
    assert_eq!(banking.asks_of(&charge_id).await, Some((1, true)));
    assert_eq!(banking.bank.reached(&charge_id), 1);
    assert_eq!(banking.bank.sent(&charge_id), 1);
}

#[tokio::test]
async fn a_rollback_whose_caller_gave_up_while_the_bank_held_the_refund_stores_the_refund_and_refunds_once()
 {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    let charge_id = format!("recharge-{recharge_id}");
    let refund_id = format!("{charge_id}-refund");
    assert_eq!(
        banking.charge(&recharge_id, "563", 3000).await.1["status"],
        0
    );

    the_caller_gives_up_while_the_bank_is_held(
        &banking,
        ROLL_BACK,
        json!({ "rechargeRequestId": recharge_id }).to_string(),
        &refund_id,
    )
    .await;
    banking.stores(&refund_id, "SUCCEEDED").await;

    let (status, answer) = banking.roll_back(&recharge_id).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "FINISHED");
    assert_eq!(banking.asks_of(&charge_id).await, Some((1, true)));
    assert_eq!(banking.asks_of(&refund_id).await, Some((1, true)));
    assert_eq!(banking.bank.reached(&refund_id), 1);
    assert_eq!(banking.bank.sent(&charge_id), 1);
    assert_eq!(banking.bank.sent(&refund_id), 1);
}

#[tokio::test]
async fn a_copy_that_finds_another_request_sending_waits_and_then_answers_unconfirmed_without_asking_the_bank()
 {
    let banking = Arc::new(
        Banking::start_timed(SendTiming {
            another_sender: Duration::from_millis(100),
            ..SendTiming::default()
        })
        .await,
    );
    let recharge_id = new_request_id();
    let charge_id = format!("recharge-{recharge_id}");
    let refund_id = format!("{charge_id}-refund");
    banking.bank.hold();

    let first = tokio::spawn({
        let (banking, recharge_id) = (banking.clone(), recharge_id.clone());
        async move { banking.charge(&recharge_id, "564", 3000).await }
    });
    until("the bank was asked", || {
        banking.bank.reached(&charge_id) == 1
    })
    .await;
    let copy = banking.charge(&recharge_id, "564", 3000).await;
    let rollback = banking.roll_back(&recharge_id).await;

    assert_eq!(copy.0, StatusCode::OK, "{}", copy.1);
    assert_eq!(copy.1["status"], 2);
    assert_eq!(rollback.0, StatusCode::OK, "{}", rollback.1);
    assert_eq!(rollback.1["outcome"], "UNCONFIRMED");
    assert_eq!(banking.bank.reached(&charge_id), 1);
    assert_eq!(banking.status_of(&refund_id).await, None);
    assert_eq!(banking.asks_of(&charge_id).await, Some((1, true)));

    banking.bank.let_go();
    assert_eq!(first.await.unwrap().1["status"], 0);
    assert_eq!(
        banking.roll_back(&recharge_id).await.1["outcome"],
        "FINISHED"
    );
    assert_eq!(banking.bank.sent(&charge_id), 1);
    assert_eq!(banking.bank.sent(&refund_id), 1);
}

#[tokio::test]
async fn a_bank_slower_than_the_wait_for_its_answer_counts_as_no_answer_and_frees_the_transfer() {
    let banking = Banking::start_timed(SendTiming {
        bank_answer: Duration::from_millis(100),
        ..SendTiming::default()
    })
    .await;
    let request_id = new_transfer_id();
    banking.bank.hold();

    let (status, answer) = banking.transfer(&request_id, "565", "3000").await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(answer["error"], "TRANSFER_NOT_CONFIRMED");
    assert_eq!(banking.bank.left(&request_id), 1);
    assert_eq!(
        banking.status_of(&request_id).await.as_deref(),
        Some("PENDING")
    );
    assert_eq!(banking.sending(&request_id).await, None);
    assert_eq!(banking.asks_of(&request_id).await, Some((1, true)));

    banking.bank.let_go();
    let (status, answer) = banking.transfer(&request_id, "565", "3000").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["transferStatus"], "SUCCEEDED");
    assert_eq!(banking.asks_of(&request_id).await, Some((2, true)));
    assert_eq!(banking.bank.sent(&request_id), 1);
}
