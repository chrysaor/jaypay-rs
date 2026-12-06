mod support;

use std::sync::Arc;

use payment_service::failpoints::{OF_A_REFUND, OF_A_REFUND_SWEEP};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, payment, request_id};
use tokio::sync::Barrier;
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
            service
                .client()
                .post(format!("{}/merchants/{merchant}/api-keys", service.service)),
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
        whole("paidOut") + whole("fees") + whole("notPaidOut"),
        "{summary}"
    );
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
        json!({"amount": 100, "reason": "FRAUDULENT", "memo": "card stolen, ticket 7"}),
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
async fn a_partly_refunded_payment_pays_out_what_is_left_and_then_takes_no_refund() {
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

    let sent: Vec<String> = service
        .jaypay
        .sent()
        .into_iter()
        .filter(|sent| sent.ends_with(" SUCCEEDED"))
        .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].ends_with(":5850 SUCCEEDED"), "{sent:?}");
    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");
    let (status, answer) = refunded(&paid, &service, json!({"reason": "DUPLICATE"})).await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::CONFLICT, &json!("PAYOUT_STARTED"))
    );
    let summary = summary(&service, &paid).await;
    assert_eq!(
        (&summary["paidOut"], &summary["fees"], &summary["refunds"]),
        (&json!(5850), &json!(150), &json!(4000))
    );
    sales_add_up(&summary);
    assert_eq!(mismatches(&service).await, json!([]));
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
    assert_eq!(unpaid, json!([]));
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
    assert_eq!(unpaid, json!([]));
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
    assert_eq!(unpaid[0]["reason"], "REFUND_IN_PROGRESS", "{unpaid}");
    assert_eq!(unpaid[0]["amount"], PRICE - FEE - 1950, "{unpaid}");
    assert_eq!(mismatches(&service).await, json!([]));
    let gauges = payment_service::RefundGauges::new(&jaypay_common::metrics::Metrics::default());
    payment_service::sweep_refunds_once(&service.payments, &gauges).await;

    let refund_id = answer["refundId"].as_i64().unwrap();
    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
    assert_eq!(mismatches(&service).await, json!([]));
    service.settle().await;
    assert_eq!(service.status_of(paid.payment_id).await, "SETTLED");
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
                .json(&json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "the payer closed the account"})),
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

#[tokio::test]
async fn a_refund_and_a_settlement_run_at_once_either_refund_or_pay_out_never_both() {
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

        let paid_out = service.status_of(paid.payment_id).await == "SETTLED";
        match status {
            StatusCode::CREATED => {
                assert_eq!(answer["refundStatus"], "SUCCEEDED");
                assert!(!paid_out, "refunded and paid out");
            }
            StatusCode::CONFLICT => {
                assert_eq!(answer["error"], "PAYOUT_STARTED");
                assert!(paid_out, "refused and not paid out");
            }
            other => panic!("{other} {answer}"),
        }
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

        service.payments.sweep_refunds().await.unwrap();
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
