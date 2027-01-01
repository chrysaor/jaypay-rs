mod support;

use std::{sync::Arc, time::Duration};

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Banking, CALLER, COMPANY_BANK_ACCOUNT_NUMBER, COMPANY_BANK_NAME, admit, new_transfer_id,
};

const PAIRS: usize = 50;
const VOID: &str = "/banking/firmbanking/void";
const CLOSE_AS_NOT_PAID: &str = "/banking/firmbanking/close-as-not-paid";
const ACCOUNT: &str = "771";
const AMOUNT: &str = "4000";
const STAFF: &str = "operator-kim";

async fn void(banking: &Banking, request_id: &str) -> (StatusCode, Value) {
    banking
        .post_json(VOID, &json!({ "requestId": request_id }).to_string())
        .await
}

fn by_a_person(request_id: &str) -> Value {
    json!({
        "requestId": request_id,
        "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
        "reason": "The bank said on the phone it never sent it",
        "reference": "CALL-7",
    })
}

async fn as_staff(banking: &Banking, path: &str, body: &Value) -> (StatusCode, Value) {
    let mut named = body.clone();
    named["staff"] = json!(STAFF);
    banking.post_json(path, &named.to_string()).await
}

async fn close_as_not_paid(banking: &Banking, request_id: &str) -> (StatusCode, Value) {
    as_staff(banking, CLOSE_AS_NOT_PAID, &by_a_person(request_id)).await
}

async fn closings(banking: &Banking) -> Vec<String> {
    banking
        .rows(
            "SELECT concat_ws(' ', request_id, action, transfer_status, changed_by, \
             coalesce(staff, '-'), coalesce(reason_code, '-'), coalesce(reason, '-'), \
             coalesce(reference, '-'), coalesce(service, '-')) \
             FROM bank_transfer_closing ORDER BY closing_id",
        )
        .await
}

fn closing(request_id: &str, action: &str, status: &str) -> String {
    format!(
        "{request_id} {action} {status} STAFF {STAFF} CONFIRMED_WITH_THE_OTHER_SIDE \
         The bank said on the phone it never sent it CALL-7 {CALLER}"
    )
}

async fn pending_after_an_unanswered_cancel(banking: &Banking, request_id: &str) {
    banking.bank.silence(ACCOUNT);
    banking.transfer(request_id, ACCOUNT, AMOUNT).await;
    banking.bank.ignore_cancels();
    assert_eq!(
        as_staff(banking, VOID, &by_a_person(request_id)).await.1["outcome"],
        "BANK_ANSWER_UNKNOWN"
    );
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
async fn a_transfer_that_arrives_after_its_void_is_refused_and_the_bank_is_not_asked() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();

    let voided = void(&banking, &request_id).await;
    let late = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    let again = void(&banking, &request_id).await;

    assert_eq!(voided.0, StatusCode::OK, "{}", voided.1);
    assert_eq!(
        voided.1,
        json!({ "requestId": request_id, "outcome": "VOIDED" })
    );
    assert_eq!(again, voided);
    assert_eq!(late.0, StatusCode::INTERNAL_SERVER_ERROR, "{}", late.1);
    assert_eq!(
        banking
            .rows("SELECT count(*)::text FROM admitted_remittance")
            .await,
        ["0"]
    );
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
    let request_id = new_transfer_id();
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
    let request_id = new_transfer_id();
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
async fn a_transfer_the_bank_did_not_answer_is_cancelled_with_the_bank_and_never_sent_again() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.silence(ACCOUNT);
    let (unanswered, _) = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    assert_eq!(unanswered, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(banking.asks_of(&request_id).await, Some((1, true)));

    let voided = void(&banking, &request_id).await;
    banking.bank.reset();
    let late = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    let inquired = banking.inquire(&request_id).await;
    let again = void(&banking, &request_id).await;

    assert_eq!(voided.0, StatusCode::OK, "{}", voided.1);
    assert_eq!(
        voided.1,
        json!({ "requestId": request_id, "outcome": "VOIDED" })
    );
    assert_eq!(again, voided);
    assert_eq!(banking.bank.cancels(&request_id), 1);
    assert_eq!(late.1["transferStatus"], "FAILED", "{}", late.1);
    assert_eq!(inquired.1["outcome"], "VOIDED", "{}", inquired.1);
    assert_eq!(banking.bank.sent(&request_id), 0);
    assert_eq!(
        banking.status_of(&request_id).await.as_deref(),
        Some("CANCELLED")
    );
    assert_eq!(
        banking.answer_of_the_bank(&request_id).await.as_deref(),
        Some("CANCELLED - false - - CANCELLED true")
    );
}

#[tokio::test]
async fn a_transfer_whose_answer_was_lost_and_that_landed_answers_its_void_as_applied() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.lose_answers(ACCOUNT);
    let (unanswered, _) = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    assert_eq!(unanswered, StatusCode::SERVICE_UNAVAILABLE);

    let refused = void(&banking, &request_id).await;

    assert_eq!(refused.0, StatusCode::OK, "{}", refused.1);
    assert_eq!(
        refused.1,
        json!({ "requestId": request_id, "outcome": "APPLIED" })
    );
    assert_eq!(banking.bank.cancels(&request_id), 1);
    assert_eq!(banking.bank.sent(&request_id), 1);
    assert_eq!(
        banking.status_of(&request_id).await.as_deref(),
        Some("SUCCEEDED")
    );
}

#[tokio::test]
async fn a_transfer_whose_cancel_the_bank_does_not_answer_stays_pending_without_a_lease_and_can_be_asked_again()
 {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.silence(ACCOUNT);
    banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    banking.bank.ignore_cancels();

    let unknown = void(&banking, &request_id).await;
    banking.bank.reset();
    let asked_again = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;

    assert_eq!(unknown.0, StatusCode::OK, "{}", unknown.1);
    assert_eq!(
        unknown.1,
        json!({ "requestId": request_id, "outcome": "BANK_ANSWER_UNKNOWN" })
    );
    assert_eq!(banking.bank.cancels(&request_id), 1);
    assert_eq!(asked_again.1["transferStatus"], "SUCCEEDED");
    assert_eq!(banking.bank.sent(&request_id), 1);
}

#[tokio::test]
async fn a_transfer_a_person_closed_as_not_paid_is_never_sent_again_and_its_bank_is_still_asked() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    banking.bank.silence(ACCOUNT);
    banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    banking.bank.ignore_cancels();
    assert_eq!(
        void(&banking, &request_id).await.1["outcome"],
        "BANK_ANSWER_UNKNOWN"
    );

    let closed = close_as_not_paid(&banking, &request_id).await;
    let again = close_as_not_paid(&banking, &request_id).await;
    banking.bank.reset();
    banking.leases_end().await;
    let resent = banking.transfer(&request_id, ACCOUNT, AMOUNT).await;
    banking
        .bank
        .answers_inquiry(&request_id, Some(support::landed()));
    let inquired = banking.inquire(&request_id).await;

    assert_eq!(closed.0, StatusCode::OK, "{}", closed.1);
    assert_eq!(
        closed.1,
        json!({ "requestId": request_id, "outcome": "CLOSED_AS_NOT_PAID" })
    );
    assert_eq!(again, closed);
    assert_eq!(resent.0, StatusCode::SERVICE_UNAVAILABLE, "{}", resent.1);
    assert_eq!(banking.bank.sent(&request_id), 0);
    assert_eq!(banking.bank.asked(&request_id), 1);
    assert_eq!(inquired.1["outcome"], "APPLIED", "{}", inquired.1);
    assert_eq!(
        banking.rows("SELECT status || ' ' || (closed_as_not_paid_at IS NOT NULL)::text FROM bank_transfer").await,
        ["SUCCEEDED true"]
    );
}

#[tokio::test]
async fn closing_a_settled_or_unknown_transfer_as_not_paid_answers_what_its_void_answers() {
    let banking = Banking::start().await;
    let unknown = new_transfer_id();
    let landed = new_transfer_id();
    banking.transfer(&landed, ACCOUNT, AMOUNT).await;

    let never_sent = close_as_not_paid(&banking, &unknown).await;
    let late = banking.transfer(&unknown, ACCOUNT, AMOUNT).await;
    let applied = close_as_not_paid(&banking, &landed).await;
    let malformed = close_as_not_paid(&banking, "has spaces").await;

    assert_eq!(never_sent.1["outcome"], "VOIDED", "{}", never_sent.1);
    assert_eq!(late.0, StatusCode::INTERNAL_SERVER_ERROR, "{}", late.1);
    assert_eq!(banking.bank.reached(&unknown), 0);
    assert_eq!(
        banking.status_of(&unknown).await.as_deref(),
        Some("CANCELLED")
    );
    assert_eq!(applied.1["outcome"], "APPLIED", "{}", applied.1);
    assert_eq!(malformed.0, StatusCode::BAD_REQUEST);
    assert_eq!(malformed.1["error"], "INVALID_REQUEST_ID");
    assert_eq!(banking.bank.cancels(&unknown), 0);
    assert_eq!(
        banking
            .rows(
                "SELECT count(*)::text FROM bank_transfer WHERE closed_as_not_paid_at IS NOT NULL"
            )
            .await,
        ["0"]
    );
}

#[tokio::test]
async fn a_transfer_whose_lease_is_held_is_not_voided() {
    let banking = Arc::new(Banking::start().await);
    let request_id = new_transfer_id();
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
    let request_id = new_transfer_id();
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
        let request_id = new_transfer_id();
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
        assert_eq!(voiding.0, StatusCode::OK, "{said}");
        if transfer.1["transferStatus"] == "SUCCEEDED" {
            assert_eq!(transfer.0, StatusCode::OK, "{said}");
            assert!(
                voiding.1["outcome"] == "APPLIED" || voiding.1["outcome"] == "BANK_ANSWER_UNKNOWN",
                "{said}"
            );
            assert_eq!(sent, 1, "{said}");
            assert_eq!(stored.as_deref(), Some("SUCCEEDED"), "{said}");
            landed += 1;
        } else {
            let recorded_first = banking
                .transfer_row(&request_id)
                .await
                .unwrap()
                .ends_with(&format!("{ACCOUNT} {AMOUNT}"));
            assert!(recorded_first || !stored_before, "{said}");
            if recorded_first {
                assert_eq!(transfer.0, StatusCode::OK, "{said}");
                assert_eq!(transfer.1["transferStatus"], "FAILED", "{said}");
            } else {
                assert_eq!(transfer.0, StatusCode::INTERNAL_SERVER_ERROR, "{said}");
            }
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

#[tokio::test]
async fn a_person_who_closes_a_transfer_as_not_paid_is_recorded_once_in_the_transaction_that_closes_it()
 {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    pending_after_an_unanswered_cancel(&banking, &request_id).await;

    let closed = close_as_not_paid(&banking, &request_id).await;
    let again = close_as_not_paid(&banking, &request_id).await;

    assert_eq!(closed.1["outcome"], "CLOSED_AS_NOT_PAID", "{}", closed.1);
    assert_eq!(again, closed);
    assert_eq!(
        closings(&banking).await,
        [
            closing(&request_id, "VOID", "PENDING"),
            closing(&request_id, "CLOSE_AS_NOT_PAID", "PENDING"),
        ]
    );
    assert_eq!(
        banking
            .rows("SELECT (closed_as_not_paid_at IS NOT NULL)::text FROM bank_transfer")
            .await,
        ["true"]
    );
}

#[tokio::test]
async fn a_void_names_the_person_who_asked_for_it_or_else_the_service() {
    let banking = Banking::start().await;
    let by_hand = new_transfer_id();
    let by_a_service = new_transfer_id();
    let unnamed = new_transfer_id();

    let voided = as_staff(&banking, VOID, &by_a_person(&by_hand)).await;
    let voided_again = as_staff(&banking, VOID, &by_a_person(&by_hand)).await;
    let by_the_service = void(&banking, &by_a_service).await;
    let refused = banking
        .send(
            reqwest::Client::new()
                .post(format!("{}{VOID}", banking.service))
                .json(&json!({ "requestId": unnamed })),
        )
        .await;

    assert_eq!(voided.1["outcome"], "VOIDED", "{}", voided.1);
    assert_eq!(voided_again, voided);
    assert_eq!(
        by_the_service.1["outcome"], "VOIDED",
        "{}",
        by_the_service.1
    );
    assert_eq!(refused.0, StatusCode::FORBIDDEN, "{}", refused.1);
    assert_eq!(refused.1["error"], "SERVICE_NOT_NAMED");
    assert_eq!(
        closings(&banking).await,
        [
            closing(&by_hand, "VOID", "CANCELLED"),
            format!(
                "{by_a_service} VOID CANCELLED SYSTEM - INSIDE_THE_NETWORK \
                 Voided by a service inside the network that named no staff member - {CALLER}"
            ),
        ]
    );
    assert_eq!(banking.status_of(&unnamed).await, None);
}

#[tokio::test]
async fn closing_as_not_paid_without_a_staff_member_and_a_reason_is_refused_and_changes_nothing() {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    pending_after_an_unanswered_cancel(&banking, &request_id).await;
    let mut without_reason = by_a_person(&request_id);
    without_reason["reason"] = json!("  ");

    let unnamed = banking
        .post_json(
            CLOSE_AS_NOT_PAID,
            &json!({ "requestId": request_id }).to_string(),
        )
        .await;
    let unexplained = as_staff(&banking, CLOSE_AS_NOT_PAID, &without_reason).await;

    assert_eq!(unnamed.0, StatusCode::FORBIDDEN, "{}", unnamed.1);
    assert_eq!(unnamed.1["error"], "STAFF_NOT_NAMED");
    assert_eq!(unexplained.0, StatusCode::BAD_REQUEST, "{}", unexplained.1);
    assert_eq!(unexplained.1["error"], "REVIEW_REASON_REQUIRED");
    assert_eq!(
        closings(&banking).await,
        [closing(&request_id, "VOID", "PENDING")]
    );
    assert_eq!(
        banking
            .rows("SELECT (closed_as_not_paid_at IS NOT NULL)::text FROM bank_transfer")
            .await,
        ["false"]
    );
}

#[tokio::test]
async fn the_staff_member_of_a_close_comes_from_the_body_that_the_calling_service_sends_and_not_from_a_header()
 {
    let banking = Banking::start().await;
    let request_id = new_transfer_id();
    pending_after_an_unanswered_cancel(&banking, &request_id).await;
    let mut too_long = by_a_person(&request_id);
    too_long["staff"] = json!("k".repeat(201));

    let by_header = banking
        .send(
            banking
                .client()
                .post(format!("{}{CLOSE_AS_NOT_PAID}", banking.service))
                .header("x-jaypay-staff", STAFF)
                .json(&by_a_person(&request_id)),
        )
        .await;
    let unreadable = banking
        .post_json(CLOSE_AS_NOT_PAID, &too_long.to_string())
        .await;
    let closed = close_as_not_paid(&banking, &request_id).await;

    assert_eq!(by_header.0, StatusCode::FORBIDDEN, "{}", by_header.1);
    assert_eq!(by_header.1["error"], "STAFF_NOT_NAMED");
    assert_eq!(unreadable.0, StatusCode::FORBIDDEN, "{}", unreadable.1);
    assert_eq!(closed.1["outcome"], "CLOSED_AS_NOT_PAID", "{}", closed.1);
    assert_eq!(
        closings(&banking).await,
        [
            closing(&request_id, "VOID", "PENDING"),
            closing(&request_id, "CLOSE_AS_NOT_PAID", "PENDING"),
        ]
    );
}

#[tokio::test]
async fn a_record_of_a_closed_transfer_is_neither_changed_nor_deleted() {
    let banking = Banking::start().await;
    as_staff(&banking, VOID, &by_a_person(&new_transfer_id())).await;
    let pool = banking.database.pool();

    let changed = sqlx::query("UPDATE bank_transfer_closing SET staff = 'somebody-else'")
        .execute(pool)
        .await;
    let deleted = sqlx::query("DELETE FROM bank_transfer_closing")
        .execute(pool)
        .await;

    assert!(changed.is_err());
    assert!(deleted.is_err());
    assert_eq!(closings(&banking).await.len(), 1);
}

#[tokio::test]
async fn a_closing_keeps_whether_the_service_that_sent_it_proved_its_name() {
    let banking = Banking::start().await;
    let proven = new_transfer_id();
    let declared = new_transfer_id();

    let by_a_proven_service = banking
        .send(
            banking
                .client()
                .post(format!("{}{VOID}", banking.service))
                .header("x-jaypay-service-proof", "PROVEN")
                .json(&json!({ "requestId": proven })),
        )
        .await;
    let by_a_declared_service = void(&banking, &declared).await;

    assert_eq!(
        by_a_proven_service.0,
        StatusCode::OK,
        "{}",
        by_a_proven_service.1
    );
    assert_eq!(
        by_a_declared_service.0,
        StatusCode::OK,
        "{}",
        by_a_declared_service.1
    );
    assert_eq!(
        banking
            .rows(
                "SELECT concat_ws(' ', request_id, service_proof) \
                 FROM bank_transfer_closing ORDER BY closing_id"
            )
            .await,
        [format!("{proven} PROVEN"), format!("{declared} DECLARED")]
    );
}
