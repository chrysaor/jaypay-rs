mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, error};

const STAFF: &str = "operator-kim";
const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const OTHER: (&str, &str) = ("otherbank", "200-2");

async fn merchant_with(service: &Payment, account: (&str, &str)) -> String {
    service.merchant_with_account(account.0, account.1).await
}

async fn act(service: &Payment, path: &str) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!("{}{path}", service.service))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank confirmed it by phone", "reference": "BANK-STATEMENT-279"})),
        )
        .await
}

async fn actions(service: &Payment) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT payment_id || ' ' || coalesce(payout_id::text, '-') || ' ' || action || ' ' || status_before || ' ' \
         || reason_code || ' ' || coalesce(reference, '-') || ' ' || staff FROM review_action ORDER BY action_id",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

async fn reason_of(service: &Payment, payment: i64) -> Option<String> {
    let (status, body) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["payments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|waiting| waiting["paymentId"] == payment)
        .map(|waiting| waiting["reason"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn a_payment_the_ledger_refused_is_settled_again_by_a_person_once_the_cause_is_fixed() {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let one = service.paid(&merchant, 9700).await;
    let two = service
        .paid(&merchant_with(&service, OTHER).await, 4825)
        .await;
    service.jaypay.with(|ledger| {
        ledger
            .ledger_refusing_with
            .insert(merchant.clone(), "PAYMENT_DEBIT_NOT_IN_LEDGER".to_owned())
    });
    service.settle().await;
    assert_eq!(
        reason_of(&service, one).await.as_deref(),
        Some("PAYMENT_DEBIT_NOT_IN_LEDGER")
    );
    service
        .jaypay
        .with(|ledger| ledger.ledger_refusing_with.clear());

    let (status, settled) = act(
        &service,
        &format!("/settlement/unpaid-payments/{one}/settle-again"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settled}");
    assert_eq!(settled["paymentStatus"], "PAID", "{settled}");
    assert_eq!(reason_of(&service, one).await.as_deref(), Some("NOT_TRIED"));
    assert_eq!(service.jaypay.sent(), ["200-2:4825 SUCCEEDED"]);
    let (not_held, body) = act(
        &service,
        &format!("/settlement/unpaid-payments/{two}/settle-again"),
    )
    .await;
    assert_eq!(not_held, StatusCode::CONFLICT, "{body}");
    assert_eq!(error(&body), "PAYMENT_NOT_HELD_BY_THE_LEDGER");

    service.settle().await;
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(
        service.jaypay.sent(),
        ["200-2:4825 SUCCEEDED", "100-1:9700 SUCCEEDED"]
    );
    assert_eq!(
        actions(&service).await,
        [format!(
            "{one} - SETTLE_AGAIN PAYMENT_DEBIT_NOT_IN_LEDGER CONFIRMED_WITH_THE_OTHER_SIDE BANK-STATEMENT-279 {STAFF}"
        )]
    );
}

#[tokio::test]
async fn a_payout_the_ledger_cannot_post_is_asked_again_by_each_run_and_paid_once_the_ledger_takes_it()
 {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let one = service.paid(&merchant, 9700).await;
    service
        .jaypay
        .with(|ledger| ledger.payouts_not_postable.insert(merchant.clone()));

    service.the_next_payout_day_begins().await;
    service.run_the_batches().await;
    let held = reason_of(&service, one).await;
    service.run_the_batches().await;
    let tried = service.jaypay.payout_records().len();
    service
        .jaypay
        .with(|ledger| ledger.payouts_not_postable.clear());
    service.settle_today().await;

    assert_eq!(held.as_deref(), Some("LEDGER_REFUSED"));
    assert_eq!(tried, 2);
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
    assert_eq!(actions(&service).await, Vec::<String>::new());
}

#[tokio::test]
async fn a_payment_the_release_before_held_as_not_postable_is_left_out_of_the_runs_until_a_person_settles_it_again()
 {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let one = service.paid(&merchant, 9700).await;
    sqlx::query(
        "UPDATE payment SET settlement_hold = 'ENTRY_NOT_POSTABLE', settlement_held_at = now() \
         WHERE payment_id = $1",
    )
    .bind(one)
    .execute(service.database.pool())
    .await
    .unwrap();

    service.settle().await;
    service.settle().await;
    let tried = service.jaypay.payout_records().len();
    let held = reason_of(&service, one).await;
    let (status, settled) = act(
        &service,
        &format!("/settlement/unpaid-payments/{one}/settle-again"),
    )
    .await;

    assert_eq!(tried, 0);
    assert_eq!(held.as_deref(), Some("ENTRY_NOT_POSTABLE"));
    assert_eq!(status, StatusCode::OK, "{settled}");
    assert_eq!(settled["paymentStatus"], "PAID", "{settled}");
    assert_eq!(service.batches().await, Vec::<String>::new());
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
    assert_eq!(
        actions(&service).await,
        [format!(
            "{one} - SETTLE_AGAIN ENTRY_NOT_POSTABLE CONFIRMED_WITH_THE_OTHER_SIDE BANK-STATEMENT-279 {STAFF}"
        )]
    );
    service.settle().await;
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
}

#[tokio::test]
async fn the_payouts_of_each_state_that_is_left_can_be_listed_and_the_two_states_of_the_old_sender_are_refused()
 {
    let service = Payment::start().await;

    for status in [
        "UNCONFIRMED",
        "PAID",
        "NOT_SENT",
        "REFUSED",
        "PAID_DESPITE_REFUSAL",
        "CLOSED_AS_PAID",
        "CLOSED_AS_NOT_PAID",
        "CLOSED_BUT_PAID",
    ] {
        let (answered, body) = service
            .get(&format!("/settlement/payouts?status={status}"))
            .await;
        assert_eq!(answered, StatusCode::OK, "{status} {body}");
    }
    for gone in ["PROCESSING", "NEEDS_REVIEW"] {
        let (answered, body) = service
            .get(&format!("/settlement/payouts?status={gone}"))
            .await;
        assert_eq!(answered, StatusCode::BAD_REQUEST, "{gone} {body}");
        assert_eq!(error(&body), "PAYOUT_STATUS_UNKNOWN");
    }
}

async fn held_by_the_reconciliation(service: &Payment, merchant: &str) {
    service.jaypay.shifts_the_ledger_of(merchant, [-1, 0, 0]);
    service
        .settlement
        .reconcile_merchants()
        .await
        .unwrap()
        .unwrap();
    let (status, listed) = service.get("/settlement/merchant-reconciliation").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["mismatches"][0]["merchantId"], merchant, "{listed}");
}

#[tokio::test]
async fn a_merchant_the_reconciliation_holds_is_not_settled_again() {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let one = service.paid(&merchant, 9700).await;
    service.jaypay.with(|ledger| {
        ledger
            .ledger_refusing_with
            .insert(merchant.clone(), "PAYMENT_DEBIT_NOT_IN_LEDGER".to_owned())
    });
    service.settle().await;
    service
        .jaypay
        .with(|ledger| ledger.ledger_refusing_with.clear());
    held_by_the_reconciliation(&service, &merchant).await;

    let (status, body) = act(
        &service,
        &format!("/settlement/unpaid-payments/{one}/settle-again"),
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(error(&body), "PAYMENT_NOT_HELD_BY_THE_LEDGER");
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
    assert_eq!(service.status_of(one).await, "PAID");
    assert_eq!(actions(&service).await, Vec::<String>::new());
}
