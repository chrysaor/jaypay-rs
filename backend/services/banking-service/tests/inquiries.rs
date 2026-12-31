mod support;

use std::{sync::Arc, time::Duration};

use banking_service::{
    application::{Bank, BankAnswer, SendTiming},
    domain::{BankDecision, BankLookup, BankTransfer, RefusalCode},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Banking, COMPANY_BANK_ACCOUNT_NUMBER, COMPANY_BANK_NAME, admit, new_transfer_id, refused_as,
    refused_but_moved, still_processing, until,
};

const PAIRS: usize = 50;
const ACCOUNT: &str = "881";
const AMOUNT: &str = "5000";

fn landed() -> BankLookup {
    BankLookup::Received {
        decision: BankDecision::Accepted,
        money_moved: true,
    }
}

fn answered(request_id: &str, outcome: &str, decision: Value, moved: Value) -> Value {
    json!({
        "requestId": request_id,
        "outcome": outcome,
        "moneyAmount": AMOUNT.parse::<i64>().unwrap(),
        "bankDecision": decision,
        "moneyMoved": moved,
        "refusalCode": null,
        "refusalMessage": null,
    })
}

fn refused(request_id: &str, outcome: &str, code: RefusalCode, moved: bool) -> Value {
    json!({
        "requestId": request_id,
        "outcome": outcome,
        "moneyAmount": AMOUNT.parse::<i64>().unwrap(),
        "bankDecision": "REFUSED",
        "moneyMoved": moved,
        "refusalCode": code.name(),
        "refusalMessage": refused_as(code).message,
    })
}

async fn sent_and_answer_lost(banking: &Banking, request_id: &str) {
    let (status, body) = banking.transfer(request_id, ACCOUNT, AMOUNT).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], "TRANSFER_NOT_CONFIRMED");
    assert_eq!(banking.asks_of(request_id).await, Some((1, true)));
    assert_eq!(banking.sending(request_id).await, None);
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
    admit(&banking.database, request_id, "KB bank", ACCOUNT, AMOUNT).await;
}

#[tokio::test]
async fn a_transfer_that_landed_is_settled_as_succeeded_by_an_inquiry_without_sending_it_again() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.lose_answers(ACCOUNT);
    sent_and_answer_lost(&banking, &request_id).await;

    let inquired = banking.inquire(&request_id).await;
    let again = banking.inquire(&request_id).await;
    let repeat = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;

    assert_eq!(inquired.0, StatusCode::OK, "{}", inquired.1);
    assert_eq!(
        inquired.1,
        answered(&request_id, "APPLIED", json!("ACCEPTED"), json!(true))
    );
    assert_eq!(again, inquired);
    assert_eq!(
        banking.answer_of_the_bank(&request_id).await.as_deref(),
        Some("SUCCEEDED ACCEPTED true - - LANDED true")
    );
    assert_eq!(repeat.1["transferStatus"], "SUCCEEDED", "{}", repeat.1);
    assert_eq!(repeat.1["moneyMoved"], true);
    assert_eq!(banking.bank.inquired(&request_id), 1);
    assert_eq!(banking.bank.asked(&request_id), 1);
    assert_eq!(banking.bank.sent(&request_id), 1);
    assert_eq!(banking.asks_of(&request_id).await, Some((1, true)));
}

#[tokio::test]
async fn a_transfer_the_bank_refused_without_moving_money_fails_with_the_reason_of_the_bank() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.refuse_as(ACCOUNT, RefusalCode::LimitExceeded);
    banking.bank.lose_answers(ACCOUNT);
    sent_and_answer_lost(&banking, &request_id).await;

    let inquired = banking.inquire(&request_id).await;
    banking.bank.reset();
    let repeat = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;

    assert_eq!(inquired.0, StatusCode::OK, "{}", inquired.1);
    assert_eq!(
        inquired.1,
        refused(&request_id, "REFUSED", RefusalCode::LimitExceeded, false)
    );
    assert_eq!(
        banking.answer_of_the_bank(&request_id).await.as_deref(),
        Some("FAILED REFUSED false BANK_REFUSED LIMIT_EXCEEDED REFUSED true")
    );
    assert_eq!(
        banking.refusal_message_of(&request_id).await,
        Some(refused_as(RefusalCode::LimitExceeded).message)
    );
    assert_eq!(repeat.1["transferStatus"], "FAILED", "{}", repeat.1);
    assert_eq!(repeat.1["refusalCode"], "LIMIT_EXCEEDED");
    assert_eq!(banking.bank.asked(&request_id), 1);
    assert_eq!(banking.bank.sent(&request_id), 0);
}

#[tokio::test]
async fn a_transfer_the_bank_refused_but_whose_money_moved_is_kept_apart_counted_and_never_sent_again()
 {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.lose_answers(ACCOUNT);
    sent_and_answer_lost(&banking, &request_id).await;
    banking.bank.answers_inquiry(
        &request_id,
        Some(refused_but_moved(RefusalCode::HolderMismatch)),
    );

    let inquired = banking.inquire(&request_id).await;
    banking.bank.reset();
    let repeat = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    let voided = banking
        .post_json(
            "/banking/firmbanking/void",
            &json!({ "requestId": request_id }).to_string(),
        )
        .await;

    assert_eq!(inquired.0, StatusCode::OK, "{}", inquired.1);
    assert_eq!(
        inquired.1,
        refused(
            &request_id,
            "REFUSED_BUT_MOVED",
            RefusalCode::HolderMismatch,
            true
        )
    );
    assert_eq!(
        banking.answer_of_the_bank(&request_id).await.as_deref(),
        Some("REFUSED_BUT_MOVED REFUSED true - HOLDER_MISMATCH REFUSED_BUT_MOVED true")
    );
    assert_eq!(repeat.0, StatusCode::OK, "{}", repeat.1);
    assert_eq!(repeat.1["transferStatus"], "SUCCEEDED");
    assert_eq!(repeat.1["bankDecision"], "REFUSED");
    assert_eq!(repeat.1["moneyMoved"], true);
    assert_eq!(repeat.1["refusalCode"], "HOLDER_MISMATCH");
    assert_eq!(voided.1["outcome"], "APPLIED");
    assert_eq!(banking.bank.asked(&request_id), 1);
    let metrics = banking.metrics().await;
    assert!(
        metrics
            .lines()
            .any(|line| line == "jaypay_bank_transfers_refused_but_moved 1"),
        "{metrics}"
    );
}

#[tokio::test]
async fn a_transfer_the_bank_still_processes_stays_pending_with_the_time_and_the_answer_of_the_inquiry()
 {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.lose_answers(ACCOUNT);
    sent_and_answer_lost(&banking, &request_id).await;
    banking
        .bank
        .answers_inquiry(&request_id, Some(still_processing()));

    let processing = banking.inquire(&request_id).await;
    let stored = banking.answer_of_the_bank(&request_id).await;
    let lease = banking.sending(&request_id).await;
    banking.bank.answers_inquiry(&request_id, Some(landed()));
    let finished = banking.inquire(&request_id).await;

    assert_eq!(processing.0, StatusCode::OK, "{}", processing.1);
    assert_eq!(
        processing.1,
        answered(
            &request_id,
            "STILL_PROCESSING",
            json!("ACCEPTED"),
            json!(false)
        )
    );
    assert_eq!(
        stored.as_deref(),
        Some("PENDING ACCEPTED false - - STILL_PROCESSING true")
    );
    assert_eq!(lease, None);
    assert_eq!(finished.1["outcome"], "APPLIED", "{}", finished.1);
    assert_eq!(
        banking.status_of(&request_id).await.as_deref(),
        Some("SUCCEEDED")
    );
    assert_eq!(banking.bank.inquired(&request_id), 2);
    assert_eq!(banking.bank.asked(&request_id), 1);
}

#[tokio::test]
async fn a_transfer_the_bank_never_received_fails_and_its_request_id_can_never_reach_the_bank() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.silence(ACCOUNT);
    sent_and_answer_lost(&banking, &request_id).await;

    let inquired = banking.inquire(&request_id).await;
    banking.bank.reset();
    let repeat = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;

    assert_eq!(inquired.0, StatusCode::OK, "{}", inquired.1);
    assert_eq!(
        inquired.1,
        answered(&request_id, "NEVER_RECEIVED", Value::Null, json!(false))
    );
    assert_eq!(
        banking.answer_of_the_bank(&request_id).await.as_deref(),
        Some("FAILED - false NEVER_RECEIVED - NEVER_RECEIVED true")
    );
    assert_eq!(repeat.0, StatusCode::OK, "{}", repeat.1);
    assert_eq!(repeat.1["transferStatus"], "FAILED");
    assert_eq!(repeat.1["moneyMoved"], false);
    assert_eq!(banking.bank.asked(&request_id), 1);
    assert_eq!(banking.bank.sent(&request_id), 0);
}

fn late(request_id: &str) -> BankTransfer {
    BankTransfer {
        request_id: request_id.to_owned(),
        from_bank_name: Some(COMPANY_BANK_NAME.to_owned()),
        from_bank_account_number: Some(COMPANY_BANK_ACCOUNT_NUMBER.to_owned()),
        to_bank_name: Some("KB bank".to_owned()),
        to_bank_account_number: Some(ACCOUNT.to_owned()),
        amount: AMOUNT.parse().unwrap(),
    }
}

#[tokio::test]
async fn a_transfer_that_reaches_the_bank_after_an_inquiry_found_nothing_is_never_paid() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.silence(ACCOUNT);
    sent_and_answer_lost(&banking, &request_id).await;
    banking.bank.reset();

    let inquired = banking.inquire(&request_id).await;
    let arrived = banking.bank.send(&late(&request_id)).await;

    assert_eq!(inquired.0, StatusCode::OK, "{}", inquired.1);
    assert_eq!(inquired.1["outcome"], "NEVER_RECEIVED", "{}", inquired.1);
    assert_eq!(
        banking.status_of(&request_id).await.as_deref(),
        Some("FAILED")
    );
    assert!(matches!(arrived, BankAnswer::Refused(_)), "{arrived:?}");
    assert_eq!(banking.bank.cancels(&request_id), 1);
    assert_eq!(banking.bank.sent(&request_id), 0);
}

#[tokio::test]
async fn a_transfer_that_reaches_the_bank_between_the_inquiry_and_the_cancel_is_recorded_as_paid() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.silence(ACCOUNT);
    sent_and_answer_lost(&banking, &request_id).await;
    banking.bank.reset();
    banking.bank.lands_after_the_inquiry(late(&request_id));

    let inquired = banking.inquire(&request_id).await;

    assert_eq!(inquired.0, StatusCode::OK, "{}", inquired.1);
    assert_eq!(
        inquired.1,
        answered(&request_id, "APPLIED", json!("ACCEPTED"), json!(true))
    );
    assert_eq!(
        banking.status_of(&request_id).await.as_deref(),
        Some("SUCCEEDED")
    );
    assert_eq!(banking.bank.cancels(&request_id), 1);
    assert_eq!(banking.bank.sent(&request_id), 1);
}

#[tokio::test]
async fn a_transfer_the_bank_never_received_and_whose_cancel_it_does_not_answer_stays_in_flight() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.silence(ACCOUNT);
    sent_and_answer_lost(&banking, &request_id).await;
    banking.bank.reset();
    banking.bank.ignore_cancels();

    let inquired = banking.inquire(&request_id).await;
    let pending = banking.status_of(&request_id).await;
    let lease = banking.sending(&request_id).await;
    banking.bank.reset();
    let arrived = banking.bank.send(&late(&request_id)).await;
    let again = banking.inquire(&request_id).await;

    assert_eq!(inquired.0, StatusCode::OK, "{}", inquired.1);
    assert_eq!(
        inquired.1,
        answered(&request_id, "BANK_DID_NOT_ANSWER", Value::Null, Value::Null)
    );
    assert_eq!(pending.as_deref(), Some("PENDING"));
    assert_eq!(lease, None);
    assert_eq!(arrived, BankAnswer::Accepted);
    assert_eq!(again.1["outcome"], "APPLIED", "{}", again.1);
    assert_eq!(
        banking.status_of(&request_id).await.as_deref(),
        Some("SUCCEEDED")
    );
    assert_eq!(banking.bank.sent(&request_id), 1);
}

#[tokio::test]
async fn an_inquiry_the_bank_does_not_answer_changes_nothing_and_says_so() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.silence(ACCOUNT);
    sent_and_answer_lost(&banking, &request_id).await;
    let before = banking.answer_of_the_bank(&request_id).await;
    banking.bank.answers_inquiry(&request_id, None);

    let inquired = banking.inquire(&request_id).await;

    assert_eq!(inquired.0, StatusCode::OK, "{}", inquired.1);
    assert_eq!(
        inquired.1,
        answered(&request_id, "BANK_DID_NOT_ANSWER", Value::Null, Value::Null)
    );
    assert_eq!(banking.answer_of_the_bank(&request_id).await, before);
    assert_eq!(before.as_deref(), Some("PENDING - - - - - false"));
    assert_eq!(banking.sending(&request_id).await, None);
    assert_eq!(banking.asks_of(&request_id).await, Some((1, true)));
}

#[tokio::test]
async fn an_inquiry_of_a_settled_transfer_answers_the_row_without_asking_the_bank() {
    let banking = Banking::start().await;
    let (landed_id, refused_id, voided_id) =
        (new_transfer_id(), new_transfer_id(), new_transfer_id());
    banking.transfer(&landed_id, ACCOUNT, AMOUNT).await;
    banking.bank.refuse_as("882", RefusalCode::NoSuchAccount);
    let refusal = banking.transfer(&refused_id, "882", AMOUNT).await;
    banking
        .post_json(
            "/banking/firmbanking/void",
            &json!({ "requestId": voided_id }).to_string(),
        )
        .await;

    let landed = banking.inquire(&landed_id).await;
    let refused_answer = banking.inquire(&refused_id).await;
    let voided = banking.inquire(&voided_id).await;

    assert_eq!(refusal.1["transferStatus"], "FAILED", "{}", refusal.1);
    assert_eq!(refusal.1["bankDecision"], "REFUSED");
    assert_eq!(refusal.1["moneyMoved"], false);
    assert_eq!(refusal.1["refusalCode"], "NO_SUCH_ACCOUNT");
    assert_eq!(
        refusal.1["refusalMessage"],
        refused_as(RefusalCode::NoSuchAccount).message
    );
    assert_eq!(
        landed.1,
        answered(&landed_id, "APPLIED", json!("ACCEPTED"), json!(true))
    );
    assert_eq!(
        refused_answer.1,
        refused(&refused_id, "REFUSED", RefusalCode::NoSuchAccount, false)
    );
    let mut closed_before_it_was_sent = answered(&voided_id, "VOIDED", Value::Null, json!(false));
    closed_before_it_was_sent["moneyAmount"] = json!(0);
    assert_eq!(voided.1, closed_before_it_was_sent);
    for request_id in [&landed_id, &refused_id, &voided_id] {
        assert_eq!(banking.bank.inquired(request_id), 0);
    }
}

#[tokio::test]
async fn an_inquiry_of_a_request_id_nobody_sent_stores_nothing_and_a_malformed_one_is_refused() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();

    let unknown = banking.inquire(&request_id).await;
    let malformed = banking.inquire("has spaces").await;
    let missing = banking
        .post_json("/banking/firmbanking/inquire", "{}")
        .await;

    assert_eq!(unknown.0, StatusCode::OK, "{}", unknown.1);
    let mut nothing_recorded = answered(&request_id, "NO_TRANSFER", Value::Null, Value::Null);
    nothing_recorded
        .as_object_mut()
        .unwrap()
        .remove("moneyAmount");
    assert_eq!(unknown.1, nothing_recorded);
    assert_eq!(banking.bank.inquired(&request_id), 0);
    for refused in [malformed, missing] {
        assert_eq!(refused.0, StatusCode::BAD_REQUEST, "{}", refused.1);
        assert_eq!(refused.1["error"], "INVALID_REQUEST_ID");
    }
    assert_eq!(
        banking.rows("SELECT request_id FROM bank_transfer").await,
        Vec::<String>::new()
    );
}

fn quick_to_give_up() -> SendTiming {
    SendTiming {
        another_sender: Duration::from_millis(300),
        ..SendTiming::default()
    }
}

#[tokio::test]
async fn an_inquiry_while_a_send_holds_the_lease_does_not_ask_the_bank_and_says_it_is_being_sent() {
    let banking = Arc::new(Banking::start_timed(quick_to_give_up()).await);
    let request_id = new_transfer_id();
    banking.bank.hold();
    let sending = tokio::spawn({
        let (banking, request_id) = (banking.clone(), request_id.clone());
        async move { banking.transfer(&request_id, ACCOUNT, AMOUNT).await }
    });
    until("the bank was asked", || {
        banking.bank.reached(&request_id) == 1
    })
    .await;

    let while_sent = banking.inquire(&request_id).await;
    banking.bank.let_go();
    let sent = sending.await.unwrap();
    let after = banking.inquire(&request_id).await;

    assert_eq!(while_sent.0, StatusCode::OK, "{}", while_sent.1);
    assert_eq!(
        while_sent.1,
        answered(&request_id, "BEING_SENT", Value::Null, Value::Null)
    );
    assert_eq!(sent.1["transferStatus"], "SUCCEEDED", "{}", sent.1);
    assert_eq!(after.1["outcome"], "APPLIED");
    assert_eq!(banking.bank.inquired(&request_id), 0);
    assert_eq!(banking.bank.sent(&request_id), 1);
}

#[tokio::test]
async fn a_send_while_an_inquiry_holds_the_lease_does_not_reach_the_bank_and_then_finds_it_closed()
{
    let banking = Arc::new(Banking::start_timed(quick_to_give_up()).await);
    let request_id = new_transfer_id();
    stored_but_never_asked(&banking, &request_id).await;
    banking.bank.hold();
    let inquiring = tokio::spawn({
        let (banking, request_id) = (banking.clone(), request_id.clone());
        async move { banking.inquire(&request_id).await }
    });
    until("the bank was asked about it", || {
        banking.bank.inquired(&request_id) == 1
    })
    .await;

    let while_inquired = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    banking.bank.let_go();
    let inquired = inquiring.await.unwrap();
    let after = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;

    assert_eq!(
        while_inquired.0,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        while_inquired.1
    );
    assert_eq!(inquired.1["outcome"], "NEVER_RECEIVED", "{}", inquired.1);
    assert_eq!(after.1["transferStatus"], "FAILED", "{}", after.1);
    assert_eq!(banking.bank.reached(&request_id), 0);
    assert_eq!(banking.asks_of(&request_id).await, Some((0, false)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_inquiry_and_a_send_at_once_end_with_the_money_moved_once_or_the_request_id_closed() {
    let banking = Arc::new(Banking::start().await);
    banking.bank.slow_down(Duration::from_millis(2));
    let (mut landed, mut closed) = (0, 0);
    for pair in 0..PAIRS {
        let request_id = new_transfer_id();
        stored_but_never_asked(&banking, &request_id).await;
        let transfer = {
            let (banking, request_id) = (banking.clone(), request_id.clone());
            async move { banking.transfer(&request_id, ACCOUNT, AMOUNT).await }
        };
        let inquiry = {
            let (banking, request_id) = (banking.clone(), request_id.clone());
            async move { banking.inquire(&request_id).await }
        };
        let (transfer, inquiry) = if pair % 2 == 0 {
            let (transfer, inquiry) = (tokio::spawn(transfer), tokio::spawn(inquiry));
            (transfer.await.unwrap(), inquiry.await.unwrap())
        } else {
            let (inquiry, transfer) = (tokio::spawn(inquiry), tokio::spawn(transfer));
            (transfer.await.unwrap(), inquiry.await.unwrap())
        };

        let said = format!("pair {pair}: transfer {transfer:?}, inquiry {inquiry:?}");
        let stored = banking.status_of(&request_id).await;
        assert_eq!(transfer.0, StatusCode::OK, "{said}");
        assert_eq!(inquiry.0, StatusCode::OK, "{said}");
        if transfer.1["transferStatus"] == "SUCCEEDED" {
            assert!(
                inquiry.1["outcome"] == "APPLIED" || inquiry.1["outcome"] == "BEING_SENT",
                "{said}"
            );
            assert_eq!(banking.bank.sent(&request_id), 1, "{said}");
            assert_eq!(stored.as_deref(), Some("SUCCEEDED"), "{said}");
            landed += 1;
        } else {
            assert_eq!(transfer.1["transferStatus"], "FAILED", "{said}");
            assert_eq!(inquiry.1["outcome"], "NEVER_RECEIVED", "{said}");
            assert_eq!(banking.bank.reached(&request_id), 0, "{said}");
            assert_eq!(stored.as_deref(), Some("FAILED"), "{said}");
            closed += 1;
        }
    }
    assert_eq!(landed + closed, PAIRS);
    assert_eq!(banking.bank.delivered().len(), landed);
}
