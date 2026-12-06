mod support;

use std::{sync::Arc, time::Duration};

use banking_service::application::SendTiming;
use reqwest::StatusCode;
use support::{Banking, COMPANY_BANK_ACCOUNT_NUMBER, COMPANY_BANK_NAME, new_request_id, until};

#[tokio::test]
async fn a_transfer_whose_caller_leaves_while_the_bank_is_held_keeps_its_row_and_is_asked_again_after_its_lease()
 {
    let banking = Arc::new(Banking::start().await);
    let request_id = new_request_id();
    let pending =
        format!("PENDING {COMPANY_BANK_NAME} {COMPANY_BANK_ACCOUNT_NUMBER} KB bank 561 3000");
    banking.bank.hold();

    let caller = tokio::spawn({
        let (banking, request_id) = (banking.clone(), request_id.clone());
        async move { banking.transfer(&request_id, "561", "3000").await }
    });
    until("the bank was asked", || {
        banking.bank.reached(&request_id) == 1
    })
    .await;
    let while_the_bank_is_held = banking.transfer_row(&request_id).await;
    caller.abort();
    until("the handler was cancelled", || {
        banking.bank.left(&request_id) == 1
    })
    .await;
    banking.bank.let_go();

    assert_eq!(while_the_bank_is_held.as_deref(), Some(pending.as_str()));
    assert_eq!(
        banking.transfer_row(&request_id).await.as_deref(),
        Some(pending.as_str())
    );
    assert_eq!(banking.bank.asked(&request_id), 0);
    assert_eq!(banking.sending(&request_id).await, Some(true));
    assert_eq!(banking.asks_of(&request_id).await, Some((1, true)));

    banking.leases_end().await;
    let (status, answer) = banking.transfer(&request_id, "561", "3000").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["transferStatus"], "SUCCEEDED");
    assert_eq!(banking.asks_of(&request_id).await, Some((2, true)));
    assert_eq!(banking.bank.sent(&request_id), 1);
}

#[tokio::test]
async fn a_charge_whose_caller_leaves_while_the_bank_is_held_keeps_its_row_and_lands_once_when_asked_again()
 {
    let banking = Arc::new(Banking::start().await);
    let recharge_id = new_request_id();
    let charge_id = format!("recharge-{recharge_id}");
    banking.bank.hold();

    let caller = tokio::spawn({
        let (banking, recharge_id) = (banking.clone(), recharge_id.clone());
        async move { banking.charge(&recharge_id, "562", 3000).await }
    });
    until("the bank was asked", || {
        banking.bank.reached(&charge_id) == 1
    })
    .await;
    let while_the_bank_is_held = banking.status_of(&charge_id).await;
    caller.abort();
    until("the handler was cancelled", || {
        banking.bank.left(&charge_id) == 1
    })
    .await;
    banking.bank.let_go();

    assert_eq!(while_the_bank_is_held.as_deref(), Some("PENDING"));
    assert_eq!(
        banking.status_of(&charge_id).await.as_deref(),
        Some("PENDING")
    );
    assert_eq!(banking.asks_of(&charge_id).await, Some((1, true)));

    banking.leases_end().await;
    let (status, answer) = banking.charge(&recharge_id, "562", 3000).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["status"], 0);
    assert_eq!(banking.bank.sent(&charge_id), 1);
}

#[tokio::test]
async fn a_rollback_whose_caller_leaves_while_the_bank_holds_the_refund_keeps_the_refund_row_and_refunds_once()
 {
    let banking = Arc::new(Banking::start().await);
    let recharge_id = new_request_id();
    let charge_id = format!("recharge-{recharge_id}");
    let refund_id = format!("{charge_id}-refund");
    assert_eq!(
        banking.charge(&recharge_id, "563", 3000).await.1["status"],
        0
    );
    banking.bank.hold();

    let caller = tokio::spawn({
        let (banking, recharge_id) = (banking.clone(), recharge_id.clone());
        async move { banking.roll_back(&recharge_id).await }
    });
    until("the bank was asked", || {
        banking.bank.reached(&refund_id) == 1
    })
    .await;
    let while_the_bank_is_held = banking.status_of(&refund_id).await;
    caller.abort();
    until("the handler was cancelled", || {
        banking.bank.left(&refund_id) == 1
    })
    .await;
    banking.bank.let_go();

    assert_eq!(while_the_bank_is_held.as_deref(), Some("PENDING"));
    assert_eq!(
        banking.status_of(&refund_id).await.as_deref(),
        Some("PENDING")
    );
    assert_eq!(
        banking.status_of(&charge_id).await.as_deref(),
        Some("SUCCEEDED")
    );
    assert_eq!(banking.asks_of(&refund_id).await, Some((1, true)));

    banking.leases_end().await;
    let (status, answer) = banking.roll_back(&recharge_id).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "FINISHED");
    assert_eq!(banking.asks_of(&charge_id).await, Some((1, true)));
    assert_eq!(banking.asks_of(&refund_id).await, Some((2, true)));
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
    let request_id = new_request_id();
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
