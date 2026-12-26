mod support;

use std::{sync::Arc, time::Duration};

use payment_service::failpoints::{
    OF_A_REFUND, OF_A_REFUND_SWEEP, REFUND_AFTER_LEDGER, REFUND_BEFORE_LEDGER,
};
use payment_service::{
    application::{PaymentUseCases, RefundRefused, StaffRefundAction},
    domain::{Reason, ReasonCode},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, logged, payment, request_id, test_policy};
use tokio::{
    sync::{Barrier, Notify},
    time::sleep,
};
use uuid::Uuid;

const PRICE: i64 = 10_000;
const FEE: i64 = 250;
const STAFF: &str = "operator-1";

struct Paid {
    payer: String,
    merchant: String,
    credential: String,
    payment_id: i64,
}

async fn paid(service: &Payment) -> Paid {
    let payer = service.jaypay.member_with_balance(100_000);
    let merchant = service
        .jaypay
        .merchant_with_account("KB", &account_number());
    let answer = service
        .pay(&payment(
            &request_id(),
            &payer,
            &merchant,
            &PRICE.to_string(),
        ))
        .await;
    assert_eq!(answer["paymentStatus"], "PAID", "{answer}");
    assert_eq!(answer["fee"], FEE, "{answer}");
    let (status, issued) = service
        .send(
            service.by_staff(
                service
                    .client()
                    .post(format!("{}/merchants/{merchant}/api-keys", service.service)),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    Paid {
        payer,
        merchant,
        credential: issued["key"].as_str().unwrap().to_owned(),
        payment_id: answer["paymentId"].as_i64().unwrap(),
    }
}

fn account_number() -> String {
    format!("acct-{}", Uuid::new_v4().simple())
}

fn idempotency() -> String {
    Uuid::new_v4().to_string()
}

enum By<'a> {
    Key(&'a str),
    Staff,
    Nobody,
}

async fn refund(
    service: &Payment,
    by: By<'_>,
    payment_id: i64,
    key: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = service
        .client()
        .post(format!("{}/payments/{payment_id}/refunds", service.service))
        .header("content-type", "application/json")
        .body(body.to_string());
    request = match by {
        By::Key(credential) => request.bearer_auth(credential),
        By::Staff => request.header("x-jaypay-staff", STAFF),
        By::Nobody => request,
    };
    if let Some(key) = key {
        request = request.header("Idempotency-Key", key);
    }
    service.send(request).await
}

async fn refunded(paid: &Paid, service: &Payment, body: Value) -> (StatusCode, Value) {
    refund(
        service,
        By::Key(&paid.credential),
        paid.payment_id,
        Some(&idempotency()),
        body,
    )
    .await
}

async fn received(service: &Payment, paid: &Paid) -> Value {
    let (status, list) = service
        .send(
            service
                .client()
                .get(format!(
                    "{}/merchants/{}/payments",
                    service.service, paid.merchant
                ))
                .bearer_auth(&paid.credential),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list["payments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|listed| listed["paymentId"] == paid.payment_id)
        .unwrap()
        .clone()
}

async fn summary(service: &Payment, paid: &Paid) -> Value {
    let (status, summary) = service
        .send(
            service
                .client()
                .get(format!(
                    "{}/merchants/{}/payments/summary",
                    service.service, paid.merchant
                ))
                .bearer_auth(&paid.credential),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    summary
}

async fn mismatches(service: &Payment) -> Value {
    service.payments.reconcile_merchants().await.unwrap();
    let (status, found) = service.get("/settlement/merchant-reconciliation").await;
    assert_eq!(status, StatusCode::OK, "{found}");
    found["mismatches"].clone()
}

async fn status_of_refund(service: &Payment, refund_id: i64) -> String {
    sqlx::query_scalar("SELECT refund_status FROM refund WHERE refund_id = $1")
        .bind(refund_id)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

fn sales_add_up(summary: &Value) {
    let whole = |field: &str| summary[field].as_i64().unwrap();
    assert_eq!(
        whole("sales") - whole("refunds"),
        whole("paidOut") + whole("fees") + whole("notPaidOut") - whole("receivable"),
        "{summary}"
    );
}

async fn paid_again(service: &Payment, paid: &Paid, price: i64) -> i64 {
    let answer = service
        .pay(&payment(
            &request_id(),
            &paid.payer,
            &paid.merchant,
            &price.to_string(),
        ))
        .await;
    assert_eq!(answer["paymentStatus"], "PAID", "{answer}");
    answer["paymentId"].as_i64().unwrap()
}

fn succeeded_transfers(service: &Payment) -> Vec<String> {
    service
        .jaypay
        .sent()
        .into_iter()
        .filter(|sent| sent.ends_with(" SUCCEEDED"))
        .map(|sent| sent.split(':').nth(1).unwrap().to_owned())
        .collect()
}

async fn negative_balances(service: &Payment) -> Value {
    let (status, listed) = service.get("/settlement/negative-balances").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    listed["merchants"].clone()
}

fn held_for(found: &Value, merchant: &str) -> Vec<String> {
    found
        .as_array()
        .unwrap()
        .iter()
        .map(|mismatch| {
            assert_eq!(mismatch["merchantId"], merchant, "{found}");
            assert_eq!(mismatch["holdsPayouts"], true, "{found}");
            mismatch["equation"].as_str().unwrap().to_owned()
        })
        .collect()
}

async fn reconciliation_of(service: &Payment, paid: &Paid) -> Value {
    let (status, found) = service
        .get(&format!("/merchants/{}/reconciliation", paid.merchant))
        .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    found["status"].clone()
}

async fn unpaid_reason_of(service: &Payment, payment_id: i64) -> Value {
    let (status, unpaid) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(status, StatusCode::OK, "{unpaid}");
    unpaid["payments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|waiting| waiting["paymentId"] == payment_id)
        .map_or(Value::Null, |waiting| waiting["reason"].clone())
}

#[tokio::test]
async fn a_merchant_refunds_part_of_a_paid_payment_and_then_what_is_left_and_the_fee_comes_back_in_proportion()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;

    let (status, first) = refunded(
        &paid,
        &service,
        json!({"amount": 4000, "reason": "REQUESTED_BY_CUSTOMER", "memo": "one cup was cold"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    assert_eq!(first["refundStatus"], "SUCCEEDED", "{first}");
    assert_eq!(
        (&first["amount"], &first["feeBack"], &first["merchantShare"]),
        (&json!(4000), &json!(100), &json!(3900))
    );
    assert_eq!(first["requesterKind"], "MERCHANT_KEY");
    assert_eq!(
        first["requester"],
        paid.credential[..11],
        "the requester is the prefix of the key, never the key"
    );
    assert_eq!(
        first["ledgerEntryKey"],
        format!("refund:{}:{}", paid.payment_id, first["refundId"])
    );
    assert_eq!(service.jaypay.balance(&paid.payer), 100_000 - PRICE + 4000);
    let listed = received(&service, &paid).await;
    assert_eq!(
        (&listed["refundedAmount"], &listed["refundableAmount"]),
        (&json!(4000), &json!(6000))
    );
    let summary_after_one = summary(&service, &paid).await;
    assert_eq!(summary_after_one["refunds"], 4000);
    assert_eq!(summary_after_one["fees"], FEE - 100);
    sales_add_up(&summary_after_one);

    let (status, rest) = refunded(&paid, &service, json!({"reason": "DUPLICATE"})).await;
    assert_eq!(status, StatusCode::CREATED, "{rest}");
    assert_eq!(
        (&rest["amount"], &rest["feeBack"], &rest["refundStatus"]),
        (&json!(6000), &json!(150), &json!("SUCCEEDED"))
    );
    assert_eq!(service.jaypay.balance(&paid.payer), 100_000);

    let (status, over) =
        refunded(&paid, &service, json!({"amount": 1, "reason": "DUPLICATE"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{over}");
    assert_eq!(over["error"], "REFUND_OVER_THE_PAYMENT");
    assert_eq!(over["refund"]["refundStatus"], "REFUSED");

    let summary = summary(&service, &paid).await;
    assert_eq!(
        (
            &summary["refunds"],
            &summary["fees"],
            &summary["notPaidOut"]
        ),
        (&json!(PRICE), &json!(0), &json!(0))
    );
    sales_add_up(&summary);
    assert!(!service.payable_ids().await.contains(&paid.payment_id));
    assert_eq!(mismatches(&service).await, json!([]));

    let (status, listed) = service
        .send(
            service
                .client()
                .get(format!(
                    "{}/payments/{}/refunds",
                    service.service, paid.payment_id
                ))
                .bearer_auth(&paid.credential),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let statuses: Vec<&str> = listed["refunds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|refund| refund["refundStatus"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["REFUSED", "SUCCEEDED", "SUCCEEDED"]);
    let flow = service.steps_and_outcomes(&format!("refund-{}", first["refundId"]));
    assert_eq!(
        flow,
        ["REFUND_REQUESTED SUCCEEDED", "PAYER_REFUNDED SUCCEEDED"]
    );
}

#[tokio::test]
async fn the_same_key_and_body_answer_the_same_refund_and_the_same_key_with_another_body_is_refused()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let key = idempotency();
    let body = json!({"amount": 1000, "reason": "MERCHANT_REQUEST"});

    let (status, first) = refund(
        &service,
        By::Key(&paid.credential),
        paid.payment_id,
        Some(&key),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let (status, again) = refund(
        &service,
        By::Key(&paid.credential),
        paid.payment_id,
        Some(&key),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{again}");
    assert_eq!(again, first);
    let (status, other) = refund(
        &service,
        By::Key(&paid.credential),
        paid.payment_id,
        Some(&key),
        json!({"amount": 2000, "reason": "MERCHANT_REQUEST"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{other}");
    assert_eq!(other["error"], "IDEMPOTENCY_KEY_REUSED");
    assert_eq!(service.jaypay.recorded_refunds(), 1);
    assert_eq!(service.jaypay.balance(&paid.payer), 100_000 - PRICE + 1000);
}

#[tokio::test]
async fn a_refund_is_refused_for_a_named_reason_and_staff_refunds_after_the_window_with_a_memo() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let other = self::paid(&service).await;

    let (status, answer) = refund(
        &service,
        By::Key(&other.credential),
        paid.payment_id,
        Some(&idempotency()),
        json!({"reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::NOT_FOUND, &json!("PAYMENT_NOT_FOUND"))
    );
    let (status, answer) = refund(
        &service,
        By::Nobody,
        paid.payment_id,
        Some(&idempotency()),
        json!({"reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::UNAUTHORIZED, &json!("INVALID_API_KEY"))
    );
    let (status, answer) = refund(
        &service,
        By::Key(&paid.credential),
        paid.payment_id,
        None,
        json!({"reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::BAD_REQUEST, &json!("IDEMPOTENCY_KEY_REQUIRED"))
    );
    for (body, error) in [
        (json!({"reason": "BECAUSE"}), "REFUND_REASON_UNKNOWN"),
        (
            json!({"amount": 0, "reason": "DUPLICATE"}),
            "INVALID_AMOUNT",
        ),
        (
            json!({"amount": 1.5, "reason": "DUPLICATE"}),
            "INVALID_AMOUNT",
        ),
        (
            json!({"reason": "DUPLICATE", "memo": "m".repeat(501)}),
            "INVALID_MEMO",
        ),
    ] {
        let (status, answer) = refunded(&paid, &service, body).await;
        assert_eq!(
            (status, &answer["error"]),
            (StatusCode::BAD_REQUEST, &json!(error))
        );
    }
    let (status, answer) = refunded(
        &paid,
        &service,
        json!({"amount": 100, "reason": "DUPLICATE", "expectedRefundableAmount": 9000}),
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::CONFLICT, &json!("REFUNDABLE_AMOUNT_CHANGED"))
    );

    sqlx::query(
        "UPDATE payment SET approved_at = now() - interval '181 days', \
         requested_at = now() - interval '181 days' WHERE payment_id = $1",
    )
    .bind(paid.payment_id)
    .execute(service.database.pool())
    .await
    .unwrap();
    let (status, answer) = refunded(&paid, &service, json!({"reason": "DUPLICATE"})).await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::CONFLICT, &json!("REFUND_WINDOW_EXPIRED"))
    );
    let (status, answer) = refund(
        &service,
        By::Staff,
        paid.payment_id,
        Some(&idempotency()),
        json!({"amount": 100, "reason": "FRAUDULENT"}),
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::BAD_REQUEST, &json!("REFUND_MEMO_REQUIRED"))
    );
    let (status, answer) = refund(
        &service,
        By::Staff,
        paid.payment_id,
        Some(&idempotency()),
        json!({"amount": 100, "reason": "FRAUDULENT", "memo": "card stolen, ticket 7", "reference": "ticket 7"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(
        (&answer["requesterKind"], &answer["requester"]),
        (&json!("STAFF"), &json!(STAFF))
    );
    assert_eq!(
        service
            .count("SELECT count(*) FROM refund WHERE refund_status = 'REFUSED'")
            .await,
        2
    );
}

#[tokio::test]
async fn a_refund_after_the_payout_leaves_the_merchant_owing_its_share_which_the_next_payout_keeps_back()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let (status, _) = refunded(
        &paid,
        &service,
        json!({"amount": 4000, "reason": "REQUESTED_BY_CUSTOMER"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    service.settle().await;
    assert_eq!(succeeded_transfers(&service), ["5850 SUCCEEDED"]);
    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");

    let (status, after) = refunded(&paid, &service, json!({"reason": "DUPLICATE"})).await;

    assert_eq!(status, StatusCode::CREATED, "{after}");
    assert_eq!(
        (
            &after["refundStatus"],
            &after["amount"],
            &after["feeBack"],
            &after["merchantShare"],
            &after["afterPayout"]
        ),
        (
            &json!("SUCCEEDED"),
            &json!(6000),
            &json!(150),
            &json!(5850),
            &json!(true)
        )
    );
    assert_eq!(service.jaypay.balance(&paid.payer), 100_000);
    let owing = summary(&service, &paid).await;
    assert_eq!(
        (
            &owing["refunds"],
            &owing["paidOut"],
            &owing["fees"],
            &owing["receivable"]
        ),
        (&json!(PRICE), &json!(5850), &json!(0), &json!(5850))
    );
    sales_add_up(&owing);
    assert_eq!(mismatches(&service).await, json!([]));

    let next = paid_again(&service, &paid, PRICE).await;
    service.settle().await;

    assert_eq!(
        succeeded_transfers(&service),
        ["5850 SUCCEEDED", "3900 SUCCEEDED"]
    );
    assert_eq!(service.status_of(next).await, "SETTLED");
    let settled = summary(&service, &paid).await;
    assert_eq!(
        (&settled["paidOut"], &settled["receivable"]),
        (&json!(5850 + 3900), &json!(0))
    );
    sales_add_up(&settled);
    assert_eq!(mismatches(&service).await, json!([]));
    assert_eq!(negative_balances(&service).await, json!([]));
}

async fn receivables_snapshot(service: &Payment) -> Vec<(String, i64, i64, i64, i64)> {
    let mut transaction = service.database.pool().begin().await.unwrap();
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *transaction)
        .await
        .unwrap();
    let rows = sqlx::query_as(include_str!(
        "../../../../docs/runbooks/merchant-receivables-payment.sql"
    ))
    .fetch_all(&mut *transaction)
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    rows
}

#[tokio::test]
async fn a_legacy_payout_attempt_without_a_quote_is_not_available_to_offset_debt() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.settle().await;
    let changed = sqlx::query(
        "UPDATE payment SET payment_status = 'PAID', payout_started_at = NULL,
                payout_owed = NULL, payout_offset = NULL, payout_posted_at = NULL,
                payout_fee = NULL, payout_quote = 0
         WHERE payment_id = $1 AND EXISTS (SELECT 1 FROM payout_payment WHERE payment_id = $1)",
    )
    .bind(paid.payment_id)
    .execute(service.database.pool())
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    assert_eq!(
        receivables_snapshot(&service).await,
        [(paid.merchant, 0, 0, 0, 1)]
    );
}

#[tokio::test]
async fn a_merchant_that_owes_more_than_it_is_owed_is_not_paid_until_its_sales_cover_what_it_owes()
{
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.settle().await;
    assert_eq!(succeeded_transfers(&service), ["9750 SUCCEEDED"]);
    let small = paid_again(&service, &paid, 5000).await;
    let (status, after) = refunded(&paid, &service, json!({"reason": "DUPLICATE"})).await;
    assert_eq!(status, StatusCode::CREATED, "{after}");
    assert_eq!(after["merchantShare"], 9750);

    service.settle().await;

    assert_eq!(succeeded_transfers(&service), ["9750 SUCCEEDED"]);
    assert_eq!(service.status_of(small).await, "PAID");
    let (_, unpaid) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(
        (
            &unpaid["payments"][0]["paymentId"],
            &unpaid["payments"][0]["reason"]
        ),
        (&json!(small), &json!("MERCHANT_BALANCE_NEGATIVE")),
        "{unpaid}"
    );
    assert_eq!(
        receivables_snapshot(&service).await,
        [(paid.merchant.clone(), 9750, 0, 4875, 0)]
    );
    let negative = negative_balances(&service).await;
    assert_eq!(
        (
            &negative[0]["merchantId"],
            &negative[0]["balance"],
            &negative[0]["owed"],
            &negative[0]["receivable"],
            &negative[0]["overdue"]
        ),
        (
            &json!(paid.merchant),
            &json!(4875 - 9750),
            &json!(4875),
            &json!(9750),
            &json!(false)
        ),
        "{negative}"
    );
    assert!(negative[0]["negativeSince"].is_string(), "{negative}");
    assert_eq!(mismatches(&service).await, json!([]));

    let large = paid_again(&service, &paid, PRICE).await;
    service.settle().await;

    assert_eq!(
        succeeded_transfers(&service),
        ["9750 SUCCEEDED", "4875 SUCCEEDED"]
    );
    assert_eq!(service.status_of(small).await, "SETTLED");
    assert_eq!(service.status_of(large).await, "SETTLED");
    assert_eq!(negative_balances(&service).await, json!([]));
    assert_eq!(
        receivables_snapshot(&service).await,
        [(paid.merchant.clone(), 9750, 9750, 0, 0)]
    );
    let settled = summary(&service, &paid).await;
    assert_eq!(settled["receivable"], 0, "{settled}");
    sales_add_up(&settled);
    assert_eq!(mismatches(&service).await, json!([]));
}

#[tokio::test]
async fn a_balance_that_stays_negative_longer_than_allowed_is_overdue_and_counted_for_the_alert() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.settle().await;
    let small = paid_again(&service, &paid, 5000).await;
    let (status, after) = refunded(&paid, &service, json!({"reason": "DUPLICATE"})).await;
    assert_eq!(status, StatusCode::CREATED, "{after}");
    payment_service::settle_once(&service.payments, &service.gauges).await;
    let metrics = service.metrics().await;
    assert!(
        metrics.contains("jaypay_merchant_balances_negative 1\n"),
        "{metrics}"
    );
    assert!(
        metrics.contains("jaypay_merchant_balances_negative_overdue 0\n"),
        "{metrics}"
    );

    sqlx::query(
        "UPDATE merchant SET negative_balance_since = now() - interval '8 days' \
         WHERE merchant_id = $1",
    )
    .bind(paid.merchant.parse::<i64>().unwrap())
    .execute(service.database.pool())
    .await
    .unwrap();
    payment_service::settle_once(&service.payments, &service.gauges).await;

    assert_eq!(negative_balances(&service).await[0]["overdue"], true);
    assert_eq!(service.status_of(small).await, "PAID");
    let metrics = service.metrics().await;
    assert!(
        metrics.contains("jaypay_merchant_balances_negative_overdue 1\n"),
        "{metrics}"
    );
}

#[tokio::test]
async fn an_open_refund_after_the_payout_holds_every_payout_of_the_merchant() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.settle().await;
    service.jaypay.with(|ledger| {
        ledger.payers_without_wallet.insert(paid.payer.clone());
    });
    let (status, waiting) = refunded(
        &paid,
        &service,
        json!({"amount": 1000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{waiting}");
    assert_eq!(waiting["refundStatus"], "NO_WALLET_TO_RECEIVE");
    let next = paid_again(&service, &paid, PRICE).await;

    service.settle().await;

    assert_eq!(succeeded_transfers(&service), ["9750 SUCCEEDED"]);
    assert_eq!(
        receivables_snapshot(&service).await,
        [(paid.merchant.clone(), 0, 0, 9750, 1)]
    );
    let (_, unpaid) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(
        (
            &unpaid["payments"][0]["paymentId"],
            &unpaid["payments"][0]["reason"]
        ),
        (&json!(next), &json!("REFUND_IN_PROGRESS")),
        "{unpaid}"
    );
    assert_eq!(mismatches(&service).await, json!([]));
}

#[tokio::test]
async fn a_refund_while_the_payout_waits_for_the_bank_leaves_the_amount_sent_as_it_was() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let account = service
        .jaypay
        .with(|ledger| ledger.accounts[&paid.merchant].1.clone());
    service
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(account.clone()));
    service.settle().await;
    let (_, unpaid) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(
        unpaid["payments"][0]["reason"], "PAYOUT_UNCONFIRMED",
        "{unpaid}"
    );

    let (status, after) = refunded(&paid, &service, json!({"reason": "DUPLICATE"})).await;

    assert_eq!(status, StatusCode::CREATED, "{after}");
    assert_eq!(
        (&after["refundStatus"], &after["afterPayout"]),
        (&json!("SUCCEEDED"), &json!(true))
    );
    assert_eq!(mismatches(&service).await, json!([]));
    service
        .jaypay
        .with(|ledger| ledger.silent_accounts.remove(&account));
    service.settle().await;

    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");
    assert_eq!(succeeded_transfers(&service), ["9750 SUCCEEDED"]);
    let asked: Vec<i64> = service.jaypay.with(|ledger| {
        ledger
            .asked
            .iter()
            .map(|transfer| transfer["moneyAmount"].as_i64().unwrap())
            .collect()
    });
    assert_eq!(asked, [9750]);
    assert_eq!(service.jaypay.inquired().len(), 1);
    let owing = summary(&service, &paid).await;
    assert_eq!(owing["receivable"], 9750, "{owing}");
    sales_add_up(&owing);
    assert_eq!(mismatches(&service).await, json!([]));
}

#[tokio::test]
async fn the_refunds_of_a_payment_come_in_pages() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    for _ in 0..3 {
        let (status, _) = refunded(
            &paid,
            &service,
            json!({"amount": 1000, "reason": "DUPLICATE"}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }
    let page = |query: String| {
        let service = &service;
        let paid = &paid;
        async move {
            service
                .send(
                    service
                        .client()
                        .get(format!(
                            "{}/payments/{}/refunds?{query}",
                            service.service, paid.payment_id
                        ))
                        .bearer_auth(&paid.credential),
                )
                .await
        }
    };

    let (status, first) = page("size=2".to_owned()).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["refunds"].as_array().unwrap().len(), 2);
    let next = first["nextBefore"].as_i64().unwrap();
    assert_eq!(first["refunds"][1]["refundId"], next);
    let (status, second) = page(format!("size=2&before={next}")).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["refunds"].as_array().unwrap().len(), 1);
    assert_eq!(second["nextBefore"], Value::Null);
    let (status, refused) = page("size=0".to_owned()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
}

#[tokio::test]
async fn a_payment_refunded_in_full_is_neither_paid_out_nor_listed_as_unpaid() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let (status, _) = refunded(&paid, &service, json!({"reason": "DUPLICATE"})).await;
    assert_eq!(status, StatusCode::CREATED);

    service.settle().await;

    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
    assert_eq!(service.status_of(paid.payment_id).await, "PAID");
    let (status, unpaid) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(unpaid["payments"], json!([]));
    let (status, answer) = service.finish(paid.payment_id).await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::CONFLICT, &json!("REFUND_IN_PROGRESS"))
    );
}

#[tokio::test]
async fn a_payment_refunded_down_to_the_fee_it_keeps_owes_the_merchant_nothing_and_is_not_paid_out()
{
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let (status, most) = refunded(
        &paid,
        &service,
        json!({"amount": PRICE - 1, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{most}");
    assert_eq!(
        (&most["feeBack"], &most["merchantShare"]),
        (&json!(FEE - 1), &json!(PRICE - FEE))
    );

    service.settle().await;

    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
    assert_eq!(service.status_of(paid.payment_id).await, "PAID");
    let (_, unpaid) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(unpaid["payments"], json!([]));
    assert_eq!(mismatches(&service).await, json!([]));
    let (status, last) = refunded(&paid, &service, json!({"reason": "DUPLICATE"})).await;
    assert_eq!(status, StatusCode::CREATED, "{last}");
    assert_eq!(
        (&last["amount"], &last["feeBack"], &last["merchantShare"]),
        (&json!(1), &json!(1), &json!(0))
    );
    assert_eq!(service.jaypay.balance(&paid.payer), 100_000);
    assert_eq!(mismatches(&service).await, json!([]));
}

#[tokio::test]
async fn refunds_sent_at_once_never_refund_more_than_the_payment() {
    let service = Arc::new(Payment::start().await);
    let paid = Arc::new(paid(&service).await);
    let at_once = Arc::new(Barrier::new(support::CONCURRENT_REQUESTS));

    let handles: Vec<_> = (0..support::CONCURRENT_REQUESTS)
        .map(|_| {
            let (service, paid, at_once) = (service.clone(), paid.clone(), at_once.clone());
            tokio::spawn(async move {
                at_once.wait().await;
                refunded(
                    &paid,
                    &service,
                    json!({"amount": 3000, "reason": "DUPLICATE"}),
                )
                .await
            })
        })
        .collect();
    let mut answers = Vec::new();
    for handle in handles {
        answers.push(handle.await);
    }

    let mut taken = 0;
    for answer in answers {
        let (status, body) = answer.unwrap();
        match status {
            StatusCode::CREATED => taken += 1,
            StatusCode::CONFLICT => assert_eq!(body["error"], "REFUND_OVER_THE_PAYMENT"),
            other => panic!("{other} {body}"),
        }
    }
    assert_eq!(taken, 3);
    assert_eq!(
        service
            .count("SELECT refunded_amount FROM payment ORDER BY payment_id LIMIT 1")
            .await,
        9000
    );
    assert_eq!(service.jaypay.balance(&paid.payer), 100_000 - PRICE + 9000);
}

#[tokio::test]
async fn one_refund_sent_many_times_at_once_is_taken_once() {
    let service = Arc::new(Payment::start().await);
    let paid = Arc::new(paid(&service).await);
    let key = Arc::new(idempotency());
    let at_once = Arc::new(Barrier::new(support::CONCURRENT_REQUESTS));

    let handles: Vec<_> = (0..support::CONCURRENT_REQUESTS)
        .map(|_| {
            let (service, paid, key, at_once) =
                (service.clone(), paid.clone(), key.clone(), at_once.clone());
            tokio::spawn(async move {
                at_once.wait().await;
                refund(
                    &service,
                    By::Key(&paid.credential),
                    paid.payment_id,
                    Some(&key),
                    json!({"amount": 3000, "reason": "DUPLICATE"}),
                )
                .await
            })
        })
        .collect();
    let mut answers = Vec::new();
    for handle in handles {
        answers.push(handle.await);
    }

    let mut ids = Vec::new();
    for answer in answers {
        let (status, body) = answer.unwrap();
        assert_eq!(status, StatusCode::CREATED, "{body}");
        ids.push(body["refundId"].clone());
    }
    ids.dedup();
    assert_eq!(ids.len(), 1);
    assert_eq!(service.count("SELECT count(*) FROM refund").await, 1);
    assert_eq!(service.jaypay.recorded_refunds(), 1);
}

#[tokio::test]
async fn a_refund_the_ledger_refuses_for_held_money_is_not_refused_for_good_and_the_sweep_finishes_it()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.refund_refusing_with = Some("MERCHANT_MONEY_HELD".to_owned()));

    let (status, answer) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(answer["refundStatus"], "REQUESTED");
    service
        .jaypay
        .with(|ledger| ledger.refund_refusing_with = None);
    let gauges = payment_service::RefundGauges::new(&jaypay_common::metrics::Metrics::default());
    service.refund_tries_grow_a_minute_older().await;
    payment_service::sweep_refunds_once(&service.payments, &gauges).await;

    let refund_id = answer["refundId"].as_i64().unwrap();
    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
    assert_eq!(mismatches(&service).await, json!([]));
}

#[tokio::test]
async fn a_refund_the_ledger_did_not_answer_holds_the_payout_until_the_sweep_finishes_it() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);

    let (status, answer) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(answer["refundStatus"], "REQUESTED");
    service.settle().await;
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
    let (_, unpaid) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(
        unpaid["payments"][0]["reason"], "REFUND_IN_PROGRESS",
        "{unpaid}"
    );
    assert_eq!(
        unpaid["payments"][0]["amount"],
        PRICE - FEE - 1950,
        "{unpaid}"
    );
    assert_eq!(mismatches(&service).await, json!([]));
    let gauges = payment_service::RefundGauges::new(&jaypay_common::metrics::Metrics::default());
    service.refund_tries_grow_a_minute_older().await;
    payment_service::sweep_refunds_once(&service.payments, &gauges).await;

    let refund_id = answer["refundId"].as_i64().unwrap();
    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
    assert_eq!(mismatches(&service).await, json!([]));
    service.settle().await;
    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");
}

#[tokio::test]
async fn a_refund_sent_again_by_the_merchant_once_the_entry_can_be_posted_keeps_no_mark_of_the_defect()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.refunds_not_postable = true);
    let key = idempotency();
    let body = json!({"amount": 2000, "reason": "DUPLICATE"});

    refund(
        &service,
        By::Key(&paid.credential),
        paid.payment_id,
        Some(&key),
        body.clone(),
    )
    .await;
    let (_, marked) = service.get("/settlement/refunds?status=REQUESTED").await;
    service
        .jaypay
        .with(|ledger| ledger.refunds_not_postable = false);
    let (status, answer) = refund(
        &service,
        By::Key(&paid.credential),
        paid.payment_id,
        Some(&key),
        body,
    )
    .await;
    let (_, succeeded) = service.get("/settlement/refunds?status=SUCCEEDED").await;

    assert!(
        marked["refunds"][0]["ledgerDefectAt"].is_string(),
        "{marked}"
    );
    assert!(status.is_success(), "{answer}");
    assert_eq!(answer["refundStatus"], "SUCCEEDED", "{answer}");
    assert!(
        succeeded["refunds"][0]["ledgerDefectAt"].is_null(),
        "{succeeded}"
    );
}

#[tokio::test]
async fn a_marked_refund_sent_again_without_an_answer_goes_back_to_the_sweep() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.refunds_not_postable = true);
    let key = idempotency();
    let body = json!({"amount": 2000, "reason": "DUPLICATE"});

    refund(
        &service,
        By::Key(&paid.credential),
        paid.payment_id,
        Some(&key),
        body.clone(),
    )
    .await;
    service.jaypay.with(|ledger| {
        ledger.refunds_not_postable = false;
        ledger.refunds_lost = 1;
    });
    refund(
        &service,
        By::Key(&paid.credential),
        paid.payment_id,
        Some(&key),
        body,
    )
    .await;
    let (_, unmarked) = service.get("/settlement/refunds?status=REQUESTED").await;
    service.refund_tries_grow_a_minute_older().await;
    service.sweep_refunds().await;
    let (_, succeeded) = service.get("/settlement/refunds?status=SUCCEEDED").await;

    assert!(
        unmarked["refunds"][0]["ledgerDefectAt"].is_null(),
        "{unmarked}"
    );
    assert_eq!(
        succeeded["refunds"].as_array().map(Vec::len),
        Some(1),
        "{succeeded}"
    );
    assert_eq!(service.jaypay.refund_calls().len(), 3);
}

#[tokio::test]
async fn a_marked_refund_whose_repeat_dies_after_the_ledger_goes_back_to_the_sweep() {
    let service = Payment::start().await;
    let failpoints = service.payments.failpoints();
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.refunds_not_postable = true);
    let key = idempotency();
    let body = json!({"amount": 2000, "reason": "DUPLICATE"});
    refund(
        &service,
        By::Key(&paid.credential),
        paid.payment_id,
        Some(&key),
        body.clone(),
    )
    .await;
    service
        .jaypay
        .with(|ledger| ledger.refunds_not_postable = false);

    fail_parallel::cfg(failpoints.clone(), REFUND_AFTER_LEDGER, "panic").unwrap();
    let died = service
        .client()
        .post(format!(
            "{}/payments/{}/refunds",
            service.service, paid.payment_id
        ))
        .bearer_auth(&paid.credential)
        .header("Idempotency-Key", &key)
        .json(&body)
        .send()
        .await;
    fail_parallel::remove(failpoints.clone(), REFUND_AFTER_LEDGER);
    service.refund_tries_grow_a_minute_older().await;
    service.sweep_refunds().await;
    let (_, succeeded) = service.get("/settlement/refunds?status=SUCCEEDED").await;

    assert!(died.is_err(), "the repeat did not die after the ledger");
    assert_eq!(
        succeeded["refunds"].as_array().map(Vec::len),
        Some(1),
        "{succeeded}"
    );
    assert_eq!(service.jaypay.recorded_refunds(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sweep_leaves_a_marked_refund_whose_repeat_is_waiting_on_the_ledger() {
    let service = Payment::start_with(
        support::Postgres::start().await,
        payment_service::Policy {
            sweep: payment_service::application::SweepPolicy {
                retry_after: Duration::from_secs(30),
                ..support::TEST_SWEEP
            },
            ..support::test_policy()
        },
    )
    .await;
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.refunds_not_postable = true);
    let key = idempotency();
    let body = json!({"amount": 2000, "reason": "DUPLICATE"});
    refund(
        &service,
        By::Key(&paid.credential),
        paid.payment_id,
        Some(&key),
        body.clone(),
    )
    .await;
    service.refund_tries_grow_a_minute_older().await;
    let released = Arc::new(Notify::new());
    service.jaypay.with(|ledger| {
        ledger.refunds_not_postable = false;
        ledger.refund_answer_held = Some(released.clone());
    });

    let repeat = refund(
        &service,
        By::Key(&paid.credential),
        paid.payment_id,
        Some(&key),
        body.clone(),
    );
    let sweep = async {
        while service.jaypay.refund_calls().len() < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _ =
            tokio::time::timeout(Duration::from_secs(5), service.payments.sweep_refunds()).await;
        released.notify_one();
    };
    tokio::join!(repeat, sweep);

    assert_eq!(service.jaypay.refund_calls().len(), 2);
    assert_eq!(service.jaypay.recorded_refunds(), 1);
}

#[tokio::test]
async fn a_late_answer_that_the_ledger_cannot_post_leaves_a_newer_unanswered_attempt_to_the_sweep()
{
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let released = Arc::new(Notify::new());
    service.jaypay.with(|ledger| {
        ledger.refunds_not_postable = true;
        ledger.refund_answer_held = Some(released.clone());
    });
    let key = idempotency();
    let body = json!({"amount": 2000, "reason": "DUPLICATE"});

    let first = refund(
        &service,
        By::Key(&paid.credential),
        paid.payment_id,
        Some(&key),
        body.clone(),
    );
    let repeat = async {
        while service.jaypay.refund_calls().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        service.jaypay.with(|ledger| {
            ledger.refunds_not_postable = false;
            ledger.refunds_lost = 1;
        });
        refund(
            &service,
            By::Key(&paid.credential),
            paid.payment_id,
            Some(&key),
            body.clone(),
        )
        .await;
        released.notify_one();
    };
    tokio::join!(first, repeat);
    service.refund_tries_grow_a_minute_older().await;
    service.sweep_refunds().await;
    let (_, succeeded) = service.get("/settlement/refunds?status=SUCCEEDED").await;

    assert_eq!(
        succeeded["refunds"].as_array().map(Vec::len),
        Some(1),
        "{succeeded}"
    );
    assert!(
        succeeded["refunds"][0]["ledgerDefectAt"].is_null(),
        "{succeeded}"
    );
    assert_eq!(service.jaypay.refund_calls().len(), 3);
}

#[tokio::test]
async fn a_refund_that_meets_an_entry_the_ledger_cannot_post_is_not_swept_again_until_staff_ask_again()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.refunds_not_postable = true);

    let (status, answer) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    let refund_id = answer["refundId"].as_i64().unwrap();
    service.refund_tries_grow_a_minute_older().await;
    service.sweep_refunds().await;
    let (_, waiting) = service.get("/settlement/refunds?status=REQUESTED").await;
    service
        .jaypay
        .with(|ledger| ledger.refunds_not_postable = false);
    let (asked, concluded) = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/settlement/refunds/{refund_id}/ask-again",
                    service.service
                ))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "SYSTEM_FAULT", "reason": "the builder of the entry is fixed", "reference": "INC-546"})),
        )
        .await;

    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(answer["refundStatus"], "REQUESTED", "{answer}");
    assert!(answer["ledgerDefectAt"].is_null(), "{answer}");
    assert_eq!(service.jaypay.refund_calls().len(), 2);
    assert_eq!(waiting["refunds"][0]["refundId"], refund_id, "{waiting}");
    assert!(
        waiting["refunds"][0]["ledgerDefectAt"].is_string(),
        "{waiting}"
    );
    assert_eq!(asked, StatusCode::OK, "{concluded}");
    assert_eq!(concluded["refundStatus"], "SUCCEEDED", "{concluded}");
    assert!(concluded["ledgerDefectAt"].is_null(), "{concluded}");
    assert_eq!(
        service
            .count("SELECT count(*) FROM review_action WHERE action = 'REFUND_ASK_AGAIN' AND refund_id IS NOT NULL")
            .await,
        1
    );
    assert_eq!(mismatches(&service).await, json!([]));
}

#[tokio::test]
async fn the_sweep_of_these_tests_takes_a_refund_that_was_tried_after_the_clock_of_the_database() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);
    let (_, answer) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    sqlx::query("UPDATE refund SET last_tried_at = now() + interval '2 seconds'")
        .execute(service.database.pool())
        .await
        .unwrap();

    service.sweep_refunds().await;

    let refund_id = answer["refundId"].as_i64().unwrap();
    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
}

#[tokio::test]
async fn a_refund_to_a_payer_without_a_wallet_waits_for_staff_who_close_it_with_a_reason() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.jaypay.with(|ledger| {
        ledger.payers_without_wallet.insert(paid.payer.clone());
    });

    let (status, answer) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(answer["refundStatus"], "NO_WALLET_TO_RECEIVE");
    let refund_id = answer["refundId"].as_i64().unwrap();
    let (status, waiting) = service
        .get("/settlement/refunds?status=NO_WALLET_TO_RECEIVE")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(waiting["refunds"][0]["refundId"], refund_id);
    assert_eq!(mismatches(&service).await, json!([]));
    service.settle().await;
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());

    let (status, closed) = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/settlement/refunds/{refund_id}/close",
                    service.service
                ))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "the payer closed the account", "reference": "call 31"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(
        (&closed["refundStatus"], &closed["refusalReason"]),
        (&json!("REFUSED"), &json!("CLOSED_BY_STAFF"))
    );
    assert_eq!(received(&service, &paid).await["refundableAmount"], PRICE);
    assert_eq!(
        service
            .count("SELECT count(*) FROM review_action WHERE action = 'REFUND_CLOSE' AND refund_id IS NOT NULL AND staff = 'operator-1'")
            .await,
        1
    );
    service.settle().await;
    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");
}

async fn waits_for_a_wallet_after_an_attempt_without_an_answer(
    service: &Payment,
    paid: &Paid,
) -> i64 {
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);
    let (_, asked) = refunded(
        paid,
        service,
        json!({"amount": PRICE, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(asked["refundStatus"], "REQUESTED", "{asked}");
    let refund_id = asked["refundId"].as_i64().unwrap();
    service.jaypay.with(|ledger| {
        ledger.payers_without_wallet.insert(paid.payer.clone());
    });
    sqlx::query("UPDATE refund SET last_tried_at = now() - interval '1 hour'")
        .execute(service.database.pool())
        .await
        .unwrap();
    service.sweep_refunds().await;
    assert_eq!(
        status_of_refund(service, refund_id).await,
        "NO_WALLET_TO_RECEIVE"
    );
    refund_id
}

fn the_first_attempt_arrives_late(service: &Payment, paid: &Paid, refund_id: i64) {
    let record = json!({
        "paymentId": paid.payment_id.to_string(),
        "refundId": refund_id.to_string(),
        "debitRequestId": format!("payment-{}-decrease", paid.payment_id),
        "payerId": paid.payer,
        "merchantId": paid.merchant,
        "amount": PRICE,
        "fee": FEE,
        "afterPayout": false,
    });
    service.jaypay.with(|ledger| {
        ledger
            .recorded_refunds
            .insert(format!("refund:{}:{refund_id}", paid.payment_id), record);
    });
}

async fn by_staff(service: &Payment, refund_id: i64, action: &str) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!(
                    "{}/settlement/refunds/{refund_id}/{action}",
                    service.service
                ))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "OTHER", "reason": "The payer has no wallet", "reference": "CASE-913"})),
        )
        .await
}

async fn started_closes(service: &Payment) -> i64 {
    service
        .count(
            "SELECT count(*) FROM review_action WHERE action = 'REFUND_CLOSE_STARTED' \
             AND reference = 'CASE-913' AND reason = 'The payer has no wallet' AND staff = 'operator-1'",
        )
        .await
}

async fn noted_closes(service: &Payment) -> i64 {
    service
        .count("SELECT count(*) FROM review_action WHERE action = 'REFUND_CLOSE'")
        .await
}

#[tokio::test]
async fn staff_cannot_close_a_refund_that_a_late_attempt_put_into_the_ledger() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let refund_id = waits_for_a_wallet_after_an_attempt_without_an_answer(&service, &paid).await;
    the_first_attempt_arrives_late(&service, &paid, refund_id);

    let (status, refused) = by_staff(&service, refund_id, "close").await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REFUND_IN_THE_LEDGER", "{refused}");
    assert_eq!(refunded_amount_of(&service, paid.payment_id).await, PRICE);
    assert_eq!(noted_closes(&service).await, 0);

    let (status, concluded) = by_staff(&service, refund_id, "ask-again").await;
    assert_eq!(status, StatusCode::OK, "{concluded}");
    assert_eq!(concluded["refundStatus"], "SUCCEEDED", "{concluded}");
    assert_eq!(service.jaypay.recorded_refunds(), 1);
}

#[tokio::test]
async fn staff_cannot_close_a_refund_while_the_ledger_does_not_say_that_it_is_void() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let refund_id = waits_for_a_wallet_after_an_attempt_without_an_answer(&service, &paid).await;
    let of_another =
        json!({"paymentId": paid.payment_id.to_string(), "refundId": "0", "outcome": "VOIDED"});
    let unknown = json!({"paymentId": paid.payment_id.to_string(), "refundId": refund_id.to_string(), "outcome": "MAYBE"});
    let no_success = json!({"paymentId": paid.payment_id.to_string(), "refundId": refund_id.to_string(), "outcome": "VOIDED"});

    for (code, body) in [
        (503, r#"{"status":503}"#.to_owned()),
        (404, String::new()),
        (200, "{}".to_owned()),
        (200, of_another.to_string()),
        (200, unknown.to_string()),
        (500, no_success.to_string()),
        (409, r#"{"error":"PAYMENT_DEBIT_NOT_IN_LEDGER"}"#.to_owned()),
    ] {
        service
            .jaypay
            .with(|ledger| ledger.refund_void_answer = Some((code, body.clone())));
        let (status, refused) = by_staff(&service, refund_id, "close").await;
        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "{code} {body} {refused}"
        );
        assert_eq!(refused["error"], "REFUND_NOT_VOIDED", "{refused}");
        assert_eq!(
            status_of_refund(&service, refund_id).await,
            "NO_WALLET_TO_RECEIVE"
        );
        assert_eq!(refunded_amount_of(&service, paid.payment_id).await, PRICE);
        assert_eq!(noted_closes(&service).await, 0);
    }
    assert_eq!(started_closes(&service).await, 7);

    service
        .jaypay
        .with(|ledger| ledger.refund_void_answer = None);
    let (status, closed) = by_staff(&service, refund_id, "close").await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(started_closes(&service).await, 8);
    assert_eq!(noted_closes(&service).await, 1);
    assert_eq!(refunded_amount_of(&service, paid.payment_id).await, 0);
}

fn why_it_is_closed(staff: &str) -> Reason {
    Reason {
        staff: staff.to_owned(),
        code: ReasonCode::Other,
        note: "The payer has no wallet".to_owned(),
        reference: Some("CASE-913".to_owned()),
    }
}

#[tokio::test]
async fn two_instances_close_a_refund_once_and_neither_closes_one_the_ledger_holds() {
    let service = Payment::start().await;
    let (one, other) = (
        service.instance(test_policy()),
        service.instance(test_policy()),
    );
    let (first, second) = (
        why_it_is_closed("operator-1"),
        why_it_is_closed("operator-2"),
    );

    let recorded = paid(&service).await;
    let refund_id =
        waits_for_a_wallet_after_an_attempt_without_an_answer(&service, &recorded).await;
    the_first_attempt_arrives_late(&service, &recorded, refund_id);
    let refused = tokio::join!(
        one.act_on_refund(refund_id, StaffRefundAction::Close, first.clone()),
        other.act_on_refund(refund_id, StaffRefundAction::Close, second.clone()),
    );
    assert_eq!(refused.0.unwrap_err(), RefundRefused::InTheLedger);
    assert_eq!(refused.1.unwrap_err(), RefundRefused::InTheLedger);
    assert_eq!(
        refunded_amount_of(&service, recorded.payment_id).await,
        PRICE
    );
    assert_eq!(noted_closes(&service).await, 0);

    let unrecorded = paid(&service).await;
    let refund_id =
        waits_for_a_wallet_after_an_attempt_without_an_answer(&service, &unrecorded).await;
    let closed = tokio::join!(
        one.act_on_refund(refund_id, StaffRefundAction::Close, first),
        other.act_on_refund(refund_id, StaffRefundAction::Close, second),
    );
    let (closed, refused) = match closed {
        (Ok(closed), Err(refused)) | (Err(refused), Ok(closed)) => (closed, refused),
        both => panic!("one of the two closes the refund: {both:?}"),
    };
    assert_eq!(closed.status.as_str(), "REFUSED");
    assert_eq!(refused, RefundRefused::NotWaiting);
    assert_eq!(noted_closes(&service).await, 1);
    assert_eq!(refunded_amount_of(&service, unrecorded.payment_id).await, 0);
}

#[tokio::test]
async fn a_refund_the_ledger_made_void_before_its_close_was_kept_ends_as_closed_when_staff_ask_again()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let refund_id = waits_for_a_wallet_after_an_attempt_without_an_answer(&service, &paid).await;
    service.jaypay.with(|ledger| {
        ledger
            .voided_refunds
            .insert(format!("refund:{}:{refund_id}", paid.payment_id));
        ledger.payers_without_wallet.clear();
    });

    let (status, ended) = by_staff(&service, refund_id, "ask-again").await;

    assert_eq!(status, StatusCode::OK, "{ended}");
    assert_eq!(
        (&ended["refundStatus"], &ended["refusalReason"]),
        (&json!("REFUSED"), &json!("CLOSED_BY_STAFF"))
    );
    assert_eq!(refunded_amount_of(&service, paid.payment_id).await, 0);
    assert_eq!(service.jaypay.recorded_refunds(), 0);
}

#[tokio::test]
async fn a_close_that_changes_nothing_makes_no_refund_void() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);
    let (_, asked) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    let refund_id = asked["refundId"].as_i64().unwrap();

    let (status, refused) = by_staff(&service, refund_id, "close").await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REFUND_NOT_WAITING", "{refused}");
    let (status, refused) = by_staff(&service, i64::MAX, "close").await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REFUND_NOT_WAITING", "{refused}");

    in_database(
        &service,
        "UPDATE refund SET refund_status = 'NO_WALLET_TO_RECEIVE'",
    )
    .await;
    let (status, refused) = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/settlement/refunds/{refund_id}/close",
                    service.service
                ))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "OTHER", "reason": "The payer has no wallet"})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REFUND_EVIDENCE_REQUIRED", "{refused}");
    assert_eq!(started_closes(&service).await, 0);
    assert_eq!(
        service
            .jaypay
            .with(|ledger| ledger.refund_void_calls.clone()),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn a_refund_and_a_settlement_run_at_once_either_refund_before_the_payout_or_leave_the_merchant_owing_its_share()
 {
    let service = Arc::new(Payment::start().await);
    for _ in 0..5 {
        let paid = Arc::new(paid(&service).await);
        let at_once = Arc::new(Barrier::new(2));
        let refunding = {
            let (service, paid, at_once) = (service.clone(), paid.clone(), at_once.clone());
            tokio::spawn(async move {
                at_once.wait().await;
                refunded(&paid, &service, json!({"reason": "DUPLICATE"})).await
            })
        };
        let settling = {
            let (service, at_once) = (service.clone(), at_once.clone());
            tokio::spawn(async move {
                at_once.wait().await;
                service.settle().await;
            })
        };
        let (status, answer) = refunding.await.unwrap();
        settling.await.unwrap();
        service.settle().await;

        assert_eq!(status, StatusCode::CREATED, "{answer}");
        assert_eq!(answer["refundStatus"], "SUCCEEDED");
        let paid_out = service.status_of(paid.payment_id).await == "SETTLED";
        assert_eq!(answer["afterPayout"], json!(paid_out), "{answer}");
        let owing = summary(&service, &paid).await;
        assert_eq!(
            owing["receivable"],
            if paid_out { PRICE - FEE } else { 0 },
            "{owing}"
        );
        sales_add_up(&owing);
        assert_eq!(mismatches(&service).await, json!([]));
    }
}

#[tokio::test]
async fn a_refund_whose_process_dies_at_any_point_is_finished_by_its_repeat_or_the_sweep_and_moves_money_once()
 {
    for &point in OF_A_REFUND.iter().chain(OF_A_REFUND_SWEEP) {
        let service = Payment::start().await;
        let failpoints = service.payments.failpoints();
        let paid = paid(&service).await;
        let key = idempotency();
        let body = json!({"amount": 3000, "reason": "DUPLICATE"});
        if OF_A_REFUND.contains(&point) {
            fail_parallel::cfg(failpoints.clone(), point, "panic").unwrap();
            let died = service
                .client()
                .post(format!(
                    "{}/payments/{}/refunds",
                    service.service, paid.payment_id
                ))
                .bearer_auth(&paid.credential)
                .header("Idempotency-Key", &key)
                .json(&body)
                .send()
                .await;
            assert!(died.is_err(), "the refund did not die at {point}");
            fail_parallel::remove(failpoints.clone(), point);
        } else {
            service.jaypay.with(|ledger| ledger.refunds_lost = 1);
            let (status, _) = refund(
                &service,
                By::Key(&paid.credential),
                paid.payment_id,
                Some(&key),
                body.clone(),
            )
            .await;
            assert_eq!(status, StatusCode::CREATED);
            fail_parallel::cfg(failpoints.clone(), point, "panic").unwrap();
            let payments = service.payments.clone();
            let died = tokio::spawn(async move { payments.sweep_refunds().await }).await;
            assert!(
                died.is_err_and(|death| death.is_panic()),
                "the sweep did not die at {point}"
            );
            fail_parallel::remove(failpoints.clone(), point);
        }

        service.sweep_refunds().await;
        let (status, answer) = refund(
            &service,
            By::Key(&paid.credential),
            paid.payment_id,
            Some(&key),
            body.clone(),
        )
        .await;

        assert_eq!(status, StatusCode::CREATED, "{point}: {answer}");
        assert_eq!(answer["refundStatus"], "SUCCEEDED", "{point}: {answer}");
        assert_eq!(
            service.count("SELECT count(*) FROM refund").await,
            1,
            "{point}"
        );
        assert_eq!(service.jaypay.recorded_refunds(), 1, "{point}");
        assert_eq!(
            service.jaypay.balance(&paid.payer),
            100_000 - PRICE + 3000,
            "{point}"
        );
        assert_eq!(mismatches(&service).await, json!([]), "{point}");
    }
}

#[test]
fn the_time_a_negative_balance_may_last_is_a_whole_number_of_seconds_from_a_minute_to_a_year() {
    use payment_service::negative_balance_overdue_after;
    use std::time::Duration;

    assert_eq!(negative_balance_overdue_after("59"), None);
    assert_eq!(
        negative_balance_overdue_after("60"),
        Some(Duration::from_secs(60))
    );
    assert_eq!(
        negative_balance_overdue_after("31536000"),
        Some(Duration::from_secs(31_536_000))
    );
    assert_eq!(negative_balance_overdue_after("31536001"), None);
    assert_eq!(negative_balance_overdue_after("7d"), None);
}

#[tokio::test]
async fn refunds_before_and_after_the_payout_raise_no_mismatch_whichever_way_the_money_of_the_payout_moved()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let (status, _) = refunded(
        &paid,
        &service,
        json!({"amount": 4000, "reason": "REQUESTED_BY_CUSTOMER"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    service.settle().await;
    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");
    let (status, after) = refunded(&paid, &service, json!({"reason": "DUPLICATE"})).await;
    assert_eq!(status, StatusCode::CREATED, "{after}");

    for moved in [
        "PAID_DESPITE_REFUSAL",
        "CLOSED_AS_PAID",
        "CLOSED_BUT_PAID",
        "PAID",
    ] {
        let changed = sqlx::query(
            "UPDATE payout SET payout_status = $1 WHERE payout_id IN \
             (SELECT payout_id FROM payout_payment WHERE payment_id = $2)",
        )
        .bind(moved)
        .bind(paid.payment_id)
        .execute(service.database.pool())
        .await
        .unwrap();
        assert_eq!(changed.rows_affected(), 1, "{moved}");
        assert_eq!(mismatches(&service).await, json!([]), "{moved}");
        assert_eq!(
            reconciliation_of(&service, &paid).await,
            "RECONCILED",
            "{moved}"
        );
    }

    let next = paid_again(&service, &paid, PRICE).await;
    service.settle().await;

    assert_eq!(
        succeeded_transfers(&service),
        ["5850 SUCCEEDED", "3900 SUCCEEDED"]
    );
    assert_eq!(service.status_of(next).await, "SETTLED");
    assert_eq!(mismatches(&service).await, json!([]));
    assert_eq!(reconciliation_of(&service, &paid).await, "RECONCILED");
}

#[tokio::test]
async fn a_refunded_amount_the_ledger_does_not_hold_holds_the_payouts_of_that_merchant_until_they_agree()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let (status, _) = refunded(
        &paid,
        &service,
        json!({"amount": 4000, "reason": "REQUESTED_BY_CUSTOMER"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let refunded_more = |by: i64| {
        sqlx::query(
            "UPDATE payment SET refunded_amount = refunded_amount + $1 WHERE payment_id = $2",
        )
        .bind(by)
        .bind(paid.payment_id)
    };
    refunded_more(1)
        .execute(service.database.pool())
        .await
        .unwrap();

    assert_eq!(
        held_for(&mismatches(&service).await, &paid.merchant),
        ["PAYABLES"]
    );
    service.settle().await;
    assert_eq!(service.status_of(paid.payment_id).await, "PAID");
    assert_eq!(
        unpaid_reason_of(&service, paid.payment_id).await,
        "MERCHANT_NOT_RECONCILED"
    );
    assert!(succeeded_transfers(&service).is_empty());

    refunded_more(-1)
        .execute(service.database.pool())
        .await
        .unwrap();
    service.settle().await;

    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");
    assert_eq!(succeeded_transfers(&service), ["5850 SUCCEEDED"]);
    assert_eq!(mismatches(&service).await, json!([]));
}

#[tokio::test]
async fn refund_entries_or_a_receivable_the_ledger_holds_apart_from_the_refunds_hold_that_merchant()
{
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.settle().await;
    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");
    let (status, after) = refunded(
        &paid,
        &service,
        json!({"amount": 4000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{after}");
    assert_eq!(after["afterPayout"], true, "{after}");
    assert_eq!(mismatches(&service).await, json!([]));

    service
        .jaypay
        .shifts_the_refunds_of(&paid.merchant, [0, -1]);
    assert_eq!(
        held_for(&mismatches(&service).await, &paid.merchant),
        ["RECEIVABLE"]
    );
    assert_eq!(reconciliation_of(&service, &paid).await, "NOT_RECONCILED");

    service.jaypay.shifts_the_refunds_of(&paid.merchant, [1, 0]);
    assert_eq!(
        held_for(&mismatches(&service).await, &paid.merchant),
        ["REFUNDS"]
    );

    service
        .jaypay
        .with(|ledger| ledger.merchant_refund_shifts.clear());
    assert_eq!(mismatches(&service).await, json!([]));
    assert_eq!(reconciliation_of(&service, &paid).await, "RECONCILED");
}

async fn quote_of(service: &Payment, payment_id: i64) -> (Option<i64>, i64, bool) {
    sqlx::query_as(
        "SELECT payout_owed, payout_quote, payout_posted_at IS NOT NULL FROM payment WHERE payment_id = $1",
    )
    .bind(payment_id)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

fn payout_asked_of_the_ledger(service: &Payment, payment_id: i64) -> Value {
    service
        .jaypay
        .with(|ledger| ledger.recorded_payouts[&payment_id.to_string()].clone())
}

#[tokio::test]
async fn a_quote_the_ledger_answers_as_stale_is_dropped_without_a_hold_and_a_later_run_pays() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.jaypay.with(|ledger| {
        ledger
            .ledger_refusing_with
            .insert(paid.merchant.clone(), "PAYOUT_QUOTE_STALE".to_owned())
    });

    service.settle().await;

    assert_eq!(quote_of(&service, paid.payment_id).await, (None, 2, false));
    assert_eq!(
        unpaid_reason_of(&service, paid.payment_id).await,
        json!("NOT_TRIED")
    );
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
    service
        .jaypay
        .with(|ledger| ledger.ledger_refusing_with.clear());
    service.settle().await;

    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");
    assert_eq!(
        quote_of(&service, paid.payment_id).await,
        (Some(PRICE - FEE), 3, true)
    );
}

#[tokio::test]
async fn a_refund_that_waits_for_the_ledger_does_not_change_the_fee_of_the_quote_the_payout_is_asked_with()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.ledger_silent.insert(paid.merchant.clone()));
    service.settle().await;
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);
    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(refund["refundStatus"], "REQUESTED", "{refund}");
    service
        .jaypay
        .with(|ledger| ledger.ledger_silent.remove(&paid.merchant));

    service.settle().await;

    let asked = payout_asked_of_the_ledger(&service, paid.payment_id);
    assert_eq!(
        (&asked["amount"], &asked["fee"]),
        (&json!(PRICE - FEE), &json!(FEE))
    );
    service.refund_tries_grow_a_minute_older().await;
    service.sweep_refunds().await;
    let refund_id = refund["refundId"].as_i64().unwrap();
    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
    assert_eq!(summary(&service, &paid).await["receivable"], 1950);
    assert_eq!(mismatches(&service).await, json!([]));
}

#[tokio::test]
async fn a_quote_the_ledger_answers_as_stale_again_for_the_same_amount_is_kept_and_the_payment_held()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.jaypay.with(|ledger| {
        ledger
            .ledger_refusing_with
            .insert(paid.merchant.clone(), "PAYOUT_QUOTE_STALE".to_owned())
    });
    service.settle().await;
    assert_eq!(quote_of(&service, paid.payment_id).await, (None, 2, false));

    service.settle().await;

    assert_eq!(
        quote_of(&service, paid.payment_id).await,
        (Some(PRICE - FEE), 3, false)
    );
    let hold: Option<String> =
        sqlx::query_scalar("SELECT settlement_hold FROM payment WHERE payment_id = $1")
            .bind(paid.payment_id)
            .fetch_one(service.database.pool())
            .await
            .unwrap();
    assert_eq!(hold.as_deref(), Some("LEDGER_REFUSED"));
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
}

async fn line_of(service: &Payment, refund_id: i64) -> (Option<String>, Option<bool>, bool, i32) {
    sqlx::query_as(
        "SELECT line_mode, asked_after_payout, after_payout, ledger_attempts FROM refund WHERE refund_id = $1",
    )
    .bind(refund_id)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

async fn hold_of(service: &Payment, payment_id: i64) -> Option<String> {
    sqlx::query_scalar("SELECT settlement_hold FROM payment WHERE payment_id = $1")
        .bind(payment_id)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

async fn refunded_amount_of(service: &Payment, payment_id: i64) -> i64 {
    sqlx::query_scalar("SELECT refunded_amount FROM payment WHERE payment_id = $1")
        .bind(payment_id)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

fn refunds_asked(service: &Payment) -> Vec<(String, bool)> {
    service.jaypay.with(|ledger| {
        ledger
            .refund_routes
            .iter()
            .cloned()
            .zip(ledger.refund_hints.iter().copied())
            .collect()
    })
}

async fn a_payout_that_only_started(service: &Payment) -> Paid {
    let paid = paid(service).await;
    service
        .jaypay
        .with(|ledger| ledger.ledger_silent.insert(paid.merchant.clone()));
    service.settle().await;
    assert_eq!(
        quote_of(service, paid.payment_id).await,
        (Some(PRICE - FEE), 1, false)
    );
    paid
}

const DECIDED: &str = "/ledger/refund-decisions";

#[tokio::test]
async fn a_refund_the_ledger_decides_before_a_payout_that_only_started_drops_the_quote_and_the_next_run_pays_what_is_left()
 {
    let service = Payment::start().await;
    let paid = a_payout_that_only_started(&service).await;
    assert_eq!(
        receivables_snapshot(&service).await,
        [(paid.merchant.clone(), 0, 0, 0, 1)]
    );

    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(
        (&refund["refundStatus"], &refund["afterPayout"]),
        (&json!("SUCCEEDED"), &json!(false)),
        "{refund}"
    );
    assert_eq!(refunds_asked(&service), [(DECIDED.to_owned(), true)]);
    assert_eq!(
        line_of(&service, refund["refundId"].as_i64().unwrap()).await,
        (Some("LEDGER".to_owned()), Some(true), false, 1)
    );
    assert_eq!(quote_of(&service, paid.payment_id).await, (None, 2, false));
    assert_eq!(summary(&service, &paid).await["receivable"], 0);
    service
        .jaypay
        .with(|ledger| ledger.ledger_silent.remove(&paid.merchant));
    service.settle().await;

    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");
    assert_eq!(succeeded_transfers(&service), ["7800 SUCCEEDED"]);
    assert_eq!(
        quote_of(&service, paid.payment_id).await,
        (Some(7800), 3, true)
    );
    assert_eq!(mismatches(&service).await, json!([]));
}

const BEFORE_THE_TURN: &str =
    "UPDATE refund_line_authority SET mode = 'LEGACY', activated_at = NULL";
const THE_RELEASE_BEFORE_TURNS_IT: &str =
    "UPDATE refund_line_authority SET mode = 'LEDGER', activated_at = now()";
const NEVER_SENT: &str = "UPDATE refund SET ledger_attempts = 0, line_mode = NULL, asked_after_payout = NULL \
     WHERE refund_status = 'REQUESTED'";
const SENT_THE_EARLIER_WAY: &str = "UPDATE refund SET line_mode = 'LEGACY'";
const SENT_BEFORE_THE_MODE_WAS_KEPT: &str =
    "UPDATE refund SET line_mode = NULL, asked_after_payout = NULL";

async fn in_database(service: &Payment, sql: &'static str) {
    sqlx::raw_sql(sql)
        .execute(service.database.pool())
        .await
        .unwrap();
}

async fn kept_of_refund(service: &Payment, refund_id: i64) -> Value {
    sqlx::query_scalar(
        "SELECT to_jsonb(refund) - 'sweep_attempts' - 'last_tried_at' FROM refund WHERE refund_id = $1",
    )
    .bind(refund_id)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_refund_first_sent_while_the_ledger_does_not_decide_waits_and_is_asked_of_the_ledger_once_it_does()
 {
    let service = Payment::start().await;
    let paid = a_payout_that_only_started(&service).await;
    in_database(&service, BEFORE_THE_TURN).await;

    let ((status, refund), said) = logged(refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    ))
    .await;
    service.sweep_refunds().await;

    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(refund["refundStatus"], "REQUESTED", "{refund}");
    assert!(
        said.lines().join("\n").contains("REFUND_LINE_NOT_TURNED"),
        "{}",
        said.lines().join("\n")
    );
    let refund_id = refund["refundId"].as_i64().unwrap();
    assert_eq!(refunds_asked(&service), []);
    assert_eq!(line_of(&service, refund_id).await, (None, None, true, 0));
    assert_eq!(refunded_amount_of(&service, paid.payment_id).await, 2000);

    in_database(&service, THE_RELEASE_BEFORE_TURNS_IT).await;
    service.sweep_refunds().await;

    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
    assert_eq!(refunds_asked(&service), [(DECIDED.to_owned(), true)]);
    assert_eq!(
        line_of(&service, refund_id).await,
        (Some("LEDGER".to_owned()), Some(true), false, 1)
    );
    assert_eq!(service.jaypay.recorded_refunds(), 1);
}

async fn asked_again_by_staff(service: &Payment, refund_id: i64) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!(
                    "{}/settlement/refunds/{refund_id}/ask-again",
                    service.service
                ))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "OTHER", "reason": "The ledger did not answer", "reference": "CASE-748"})),
        )
        .await
}

const MARKED_AS_A_DEFECT: &str = "UPDATE refund SET ledger_defect_at = now()";
const WITHOUT_A_WALLET: &str = "UPDATE refund SET refund_status = 'NO_WALLET_TO_RECEIVE'";

#[tokio::test]
async fn a_refund_first_sent_the_earlier_way_is_not_sent_again_and_its_row_is_left_to_the_release_before()
 {
    for sent in [SENT_THE_EARLIER_WAY, SENT_BEFORE_THE_MODE_WAS_KEPT] {
        let service = Payment::start().await;
        let paid = paid(&service).await;
        service.jaypay.with(|ledger| ledger.refunds_lost = 1);
        let (_, lost) = refunded(
            &paid,
            &service,
            json!({"amount": 2000, "reason": "DUPLICATE"}),
        )
        .await;
        let refund_id = lost["refundId"].as_i64().unwrap();
        in_database(&service, sent).await;
        let before = kept_of_refund(&service, refund_id).await;

        let ((), said) = logged(service.sweep_refunds()).await;

        let said = said.lines().join("\n");
        assert!(
            said.contains("REFUND_SENT_BEFORE_THE_TURN"),
            "{sent}: {said}"
        );
        assert!(!said.contains("WARN"), "{sent}: {said}");
        assert_eq!(service.jaypay.refund_calls().len(), 1, "{sent}");
        assert_eq!(kept_of_refund(&service, refund_id).await, before, "{sent}");
        assert_eq!(
            refunded_amount_of(&service, paid.payment_id).await,
            2000,
            "{sent}"
        );
    }
}

#[tokio::test]
async fn staff_who_ask_again_for_a_refund_that_is_not_sent_are_refused_and_nothing_of_it_changes() {
    for left in [
        [SENT_THE_EARLIER_WAY, MARKED_AS_A_DEFECT],
        [SENT_THE_EARLIER_WAY, WITHOUT_A_WALLET],
        [SENT_BEFORE_THE_MODE_WAS_KEPT, MARKED_AS_A_DEFECT],
        [NEVER_SENT, BEFORE_THE_TURN],
    ] {
        let service = Payment::start().await;
        let paid = paid(&service).await;
        service.jaypay.with(|ledger| ledger.refunds_lost = 1);
        let (_, lost) = refunded(
            &paid,
            &service,
            json!({"amount": 2000, "reason": "DUPLICATE"}),
        )
        .await;
        let refund_id = lost["refundId"].as_i64().unwrap();
        for sql in left {
            in_database(&service, sql).await;
        }
        let before = kept_of_refund(&service, refund_id).await;

        let (status, answer) = asked_again_by_staff(&service, refund_id).await;

        assert_eq!(status, StatusCode::CONFLICT, "{left:?}: {answer}");
        assert_eq!(answer["error"], "REFUND_NOT_WAITING", "{left:?}: {answer}");
        assert_eq!(
            kept_of_refund(&service, refund_id).await,
            before,
            "{left:?}"
        );
        assert_eq!(service.jaypay.refund_calls().len(), 1, "{left:?}");
        assert_eq!(
            service
                .count("SELECT count(*) FROM review_action WHERE refund_id IS NOT NULL")
                .await,
            0,
            "{left:?}"
        );
    }
}

#[tokio::test]
async fn a_refund_without_a_wallet_that_was_sent_the_earlier_way_is_closed_by_staff_and_given_back()
{
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.payers_without_wallet.insert(paid.payer.clone()));
    let (_, waiting) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(waiting["refundStatus"], "NO_WALLET_TO_RECEIVE", "{waiting}");
    in_database(&service, SENT_THE_EARLIER_WAY).await;

    let (status, closed) = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/settlement/refunds/{}/close",
                    service.service, waiting["refundId"]
                ))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "OTHER", "reason": "The ledger holds no entry", "reference": "CASE-748"})),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(closed["refundStatus"], "REFUSED", "{closed}");
    assert_eq!(refunded_amount_of(&service, paid.payment_id).await, 0);
}

#[tokio::test]
async fn a_stale_quote_is_kept_and_the_payment_held_while_a_refund_the_ledger_did_not_answer_counts_on_it()
 {
    let service = Payment::start().await;
    let paid = a_payout_that_only_started(&service).await;
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);
    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(
        (&refund["refundStatus"], &refund["afterPayout"]),
        (&json!("REQUESTED"), &json!(true)),
        "{refund}"
    );
    service.jaypay.with(|ledger| {
        ledger.ledger_silent.remove(&paid.merchant);
        ledger
            .ledger_refusing_with
            .insert(paid.merchant.clone(), "PAYOUT_QUOTE_STALE".to_owned())
    });

    service.settle().await;

    assert_eq!(
        quote_of(&service, paid.payment_id).await,
        (Some(PRICE - FEE), 1, false)
    );
    assert_eq!(
        hold_of(&service, paid.payment_id).await.as_deref(),
        Some("LEDGER_REFUSED")
    );
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn workers_that_begin_the_first_attempt_of_a_refund_while_the_release_before_turns_the_line_send_it_only_by_the_ledger_and_with_one_hint()
 {
    let service = Payment::start().await;
    let (one, other) = (
        service.instance(test_policy()),
        service.instance(test_policy()),
    );
    for round in 0..12 {
        let paid = paid(&service).await;
        service.jaypay.with(|ledger| ledger.refunds_lost = 1);
        let (_, waiting) = refunded(
            &paid,
            &service,
            json!({"amount": 2000, "reason": "DUPLICATE"}),
        )
        .await;
        let refund_id = waiting["refundId"].as_i64().unwrap();
        in_database(&service, NEVER_SENT).await;
        in_database(&service, BEFORE_THE_TURN).await;
        service.jaypay.with(|ledger| {
            ledger.refund_routes.clear();
            ledger.refund_hints.clear()
        });
        service.refund_tries_grow_a_minute_older().await;
        let turn = async {
            sleep(Duration::from_millis(round % 4)).await;
            in_database(&service, THE_RELEASE_BEFORE_TURNS_IT).await
        };

        let (first, second, ()) = tokio::join!(one.sweep_refunds(), other.sweep_refunds(), turn);
        let during = refunds_asked(&service).len();
        service.sweep_refunds().await;

        assert_eq!((first, second), (Ok(()), Ok(())), "round {round}");
        assert!(during <= 2, "round {round}: {during}");
        let asked = refunds_asked(&service);
        assert!(!asked.is_empty(), "round {round}");
        assert!(
            asked
                .iter()
                .all(|sent| *sent == (DECIDED.to_owned(), false)),
            "round {round}: {asked:?}"
        );
        assert_eq!(
            line_of(&service, refund_id).await,
            (
                Some("LEDGER".to_owned()),
                Some(false),
                false,
                i32::try_from(asked.len()).unwrap()
            ),
            "round {round}"
        );
        assert_eq!(
            status_of_refund(&service, refund_id).await,
            "SUCCEEDED",
            "round {round}"
        );
        assert_eq!(
            service.jaypay.recorded_refunds(),
            usize::try_from(round).unwrap() + 1,
            "round {round}"
        );
    }
}

#[tokio::test]
async fn a_refund_whose_process_dies_between_the_mode_it_kept_and_the_ledger_is_sent_again_with_that_mode_and_gives_back_once()
 {
    let service = Payment::start().await;
    let failpoints = service.payments.failpoints();
    let paid = a_payout_that_only_started(&service).await;
    fail_parallel::cfg(failpoints.clone(), REFUND_BEFORE_LEDGER, "panic").unwrap();
    let died = service
        .client()
        .post(format!(
            "{}/payments/{}/refunds",
            service.service, paid.payment_id
        ))
        .bearer_auth(&paid.credential)
        .header("Idempotency-Key", idempotency())
        .json(&json!({"amount": 2000, "reason": "DUPLICATE"}))
        .send()
        .await;
    fail_parallel::remove(failpoints.clone(), REFUND_BEFORE_LEDGER);
    let refund_id: i64 = sqlx::query_scalar("SELECT refund_id FROM refund WHERE payment_id = $1")
        .bind(paid.payment_id)
        .fetch_one(service.database.pool())
        .await
        .unwrap();
    let kept = line_of(&service, refund_id).await;
    sqlx::query("UPDATE refund_line_authority SET mode = 'LEGACY', activated_at = NULL")
        .execute(service.database.pool())
        .await
        .unwrap();

    service.sweep_refunds().await;

    assert!(died.is_err(), "the request did not die before the ledger");
    assert_eq!(kept, (Some("LEDGER".to_owned()), Some(true), true, 1));
    assert_eq!(refunds_asked(&service), [(DECIDED.to_owned(), true)]);
    assert_eq!(
        line_of(&service, refund_id).await,
        (Some("LEDGER".to_owned()), Some(true), false, 2)
    );
    assert_eq!(service.jaypay.recorded_refunds(), 1);
    assert_eq!(quote_of(&service, paid.payment_id).await, (None, 2, false));
}

#[tokio::test]
async fn an_answer_of_the_ledger_that_does_not_say_what_it_recorded_neither_concludes_nor_refuses_the_refund()
 {
    for answer in [
        "no side",
        "another refund",
        "REFUND_RECORDED_OTHERWISE",
        "UNHEARD_OF",
    ] {
        let service = Payment::start().await;
        let paid = paid(&service).await;
        service.jaypay.with(|ledger| match answer {
            "no side" => ledger.refund_answers_without_the_line = true,
            "another refund" => ledger.refund_answers_of_another_refund = true,
            error => ledger.refund_refusing_with = Some(error.to_owned()),
        });

        let (status, refund) = refunded(
            &paid,
            &service,
            json!({"amount": 2000, "reason": "DUPLICATE"}),
        )
        .await;
        service.sweep_refunds().await;

        assert_eq!(status, StatusCode::CREATED, "{answer}: {refund}");
        assert_eq!(refund["refundStatus"], "REQUESTED", "{answer}: {refund}");
        assert_eq!(
            service
                .count("SELECT count(*) FROM refund WHERE ledger_defect_at IS NOT NULL")
                .await,
            1,
            "{answer}"
        );
        assert_eq!(
            refunded_amount_of(&service, paid.payment_id).await,
            2000,
            "{answer}"
        );
        assert_eq!(service.jaypay.refund_calls().len(), 1, "{answer}");
    }
}

#[tokio::test]
async fn a_refusal_of_the_ledger_that_says_nothing_was_recorded_refuses_the_refund_the_ledger_decides()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.refund_refusing_with = Some("REFUND_OVER_THE_PAYMENT".to_owned()));

    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT, "{refund}");
    assert_eq!(refund["refund"]["refundStatus"], "REFUSED", "{refund}");
    assert_eq!(refunded_amount_of(&service, paid.payment_id).await, 0);
}

#[tokio::test]
async fn when_the_refund_decision_route_returns_404_only_that_route_is_retried() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.refund_decision_missing = true);

    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    service.sweep_refunds().await;
    let refund_id = refund["refundId"].as_i64().unwrap();
    let while_missing = status_of_refund(&service, refund_id).await;
    service
        .jaypay
        .with(|ledger| ledger.refund_decision_missing = false);
    service.sweep_refunds().await;

    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert!(refund["ledgerDefectAt"].is_null(), "{refund}");
    assert_eq!(while_missing, "REQUESTED");
    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
    assert_eq!(
        service.jaypay.with(|ledger| ledger.refund_routes.clone()),
        [DECIDED, DECIDED, DECIDED]
    );
    assert_eq!(service.jaypay.recorded_refunds(), 1);
}

#[tokio::test]
async fn a_refund_the_ledger_decides_before_a_payout_the_ledger_answered_as_recorded_keeps_the_quote_and_holds_the_payment()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let account = service
        .jaypay
        .with(|ledger| ledger.accounts[&paid.merchant].1.clone());
    service
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(account.clone()));
    service.settle().await;
    service
        .jaypay
        .with(|ledger| ledger.recorded_payouts.clear());

    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(
        (&refund["refundStatus"], &refund["afterPayout"]),
        (&json!("SUCCEEDED"), &json!(false)),
        "{refund}"
    );
    assert_eq!(
        quote_of(&service, paid.payment_id).await,
        (Some(PRICE - FEE), 1, true)
    );
    assert_eq!(
        hold_of(&service, paid.payment_id).await.as_deref(),
        Some("LEDGER_REFUSED")
    );
}

#[tokio::test]
async fn a_refund_asked_before_a_payout_only_the_ledger_holds_is_taken_as_one_after_it_and_the_payment_is_held()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.jaypay.with(|ledger| {
        ledger.recorded_payouts.insert(
            paid.payment_id.to_string(),
            json!({"amount": PRICE - FEE, "merchantId": paid.merchant}),
        )
    });

    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 1000, "reason": "DUPLICATE"}),
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(
        (&refund["refundStatus"], &refund["afterPayout"]),
        (&json!("SUCCEEDED"), &json!(true)),
        "{refund}"
    );
    assert_eq!(refunds_asked(&service), [(DECIDED.to_owned(), false)]);
    assert_eq!(
        hold_of(&service, paid.payment_id).await.as_deref(),
        Some("LEDGER_REFUSED")
    );
}

#[tokio::test]
async fn a_quote_dropped_for_a_refund_takes_the_refunds_that_wait_for_the_ledger_to_the_side_before_the_payout_and_keeps_what_they_were_asked_with()
 {
    let service = Payment::start().await;
    let paid = a_payout_that_only_started(&service).await;
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);
    let (_, waiting) = refunded(
        &paid,
        &service,
        json!({"amount": 1000, "reason": "DUPLICATE"}),
    )
    .await;
    let waiting_id = waiting["refundId"].as_i64().unwrap();
    assert_eq!(
        (&waiting["refundStatus"], &waiting["afterPayout"]),
        (&json!("REQUESTED"), &json!(true)),
        "{waiting}"
    );

    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(refund["afterPayout"], false, "{refund}");
    assert_eq!(quote_of(&service, paid.payment_id).await, (None, 2, false));
    assert_eq!(
        line_of(&service, waiting_id).await,
        (Some("LEDGER".to_owned()), Some(true), false, 1)
    );
    assert_eq!(mismatches(&service).await, json!([]));
    service.sweep_refunds().await;
    assert_eq!(
        refunds_asked(&service),
        [
            (DECIDED.to_owned(), true),
            (DECIDED.to_owned(), true),
            (DECIDED.to_owned(), true)
        ]
    );
    assert_eq!(status_of_refund(&service, waiting_id).await, "SUCCEEDED");
    assert_eq!(mismatches(&service).await, json!([]));
}

#[tokio::test]
async fn a_quote_dropped_for_a_refund_leaves_a_payment_held_for_an_entry_that_was_not_postable_to_a_person()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.payouts_not_postable.insert(paid.merchant.clone()));
    service.settle().await;
    assert_eq!(
        unpaid_reason_of(&service, paid.payment_id).await,
        json!("ENTRY_NOT_POSTABLE")
    );
    service
        .jaypay
        .with(|ledger| ledger.payouts_not_postable.clear());

    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(refund["afterPayout"], false, "{refund}");
    assert_eq!(quote_of(&service, paid.payment_id).await, (None, 2, false));
    service.settle().await;
    assert_eq!(service.status_of(paid.payment_id).await, "PAID");
    assert_eq!(
        hold_of(&service, paid.payment_id).await.as_deref(),
        Some("ENTRY_NOT_POSTABLE")
    );
    let (asked, settled) = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/settlement/unpaid-payments/{}/settle-again",
                    service.service, paid.payment_id
                ))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "SYSTEM_FAULT", "reason": "the builder of the entry is fixed", "reference": "INC-730"})),
        )
        .await;
    assert_eq!(asked, StatusCode::OK, "{settled}");
    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");
    assert_eq!(succeeded_transfers(&service), ["7800 SUCCEEDED"]);
}

#[tokio::test]
async fn a_payment_held_for_an_entry_that_was_not_postable_keeps_that_hold_when_the_ledger_takes_a_refund_as_one_after_a_payout()
 {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    sqlx::query(
        "UPDATE payment SET settlement_hold = 'ENTRY_NOT_POSTABLE', settlement_held_at = now() - interval '2 hours' WHERE payment_id = $1",
    )
    .bind(paid.payment_id)
    .execute(service.database.pool())
    .await
    .unwrap();
    service.jaypay.with(|ledger| {
        ledger.recorded_payouts.insert(
            paid.payment_id.to_string(),
            json!({"amount": PRICE - FEE, "merchantId": paid.merchant}),
        )
    });

    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 1000, "reason": "DUPLICATE"}),
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(refund["afterPayout"], true, "{refund}");
    assert_eq!(
        service
            .count(
                "SELECT count(*) FROM payment WHERE settlement_hold = 'ENTRY_NOT_POSTABLE' AND settlement_held_at < now() - interval '1 hour'"
            )
            .await,
        1
    );
}

#[tokio::test]
async fn a_quote_dropped_for_a_refund_takes_the_hold_of_a_refusal_of_its_entry_with_it() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    service.jaypay.with(|ledger| {
        ledger.ledger_refusing_with.insert(
            paid.merchant.clone(),
            "PAYOUT_RECORDED_OTHERWISE".to_owned(),
        )
    });
    service.settle().await;
    assert_eq!(
        hold_of(&service, paid.payment_id).await.as_deref(),
        Some("LEDGER_REFUSED")
    );
    service
        .jaypay
        .with(|ledger| ledger.ledger_refusing_with.clear());

    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(refund["afterPayout"], false, "{refund}");
    assert_eq!(quote_of(&service, paid.payment_id).await, (None, 2, false));
    assert_eq!(hold_of(&service, paid.payment_id).await, None);
    service.settle().await;
    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");
    assert_eq!(succeeded_transfers(&service), ["7800 SUCCEEDED"]);
}
