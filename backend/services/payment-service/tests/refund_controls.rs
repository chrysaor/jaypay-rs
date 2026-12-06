mod support;

use std::sync::Arc;

use jaypay_common::metrics::Metrics;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, payment, request_id};
use tokio::sync::Barrier;
use uuid::Uuid;

const PRICE: i64 = 10_000;
const OPERATOR: &str = "operator-1";
const SECOND_OPERATOR: &str = "operator-2";

struct Paid {
    payer: String,
    merchant: String,
    credential: String,
    payment_id: i64,
}

fn account_number() -> String {
    format!("acct-{}", Uuid::new_v4().simple())
}

fn idempotency() -> String {
    Uuid::new_v4().to_string()
}

async fn issued(service: &Payment, merchant: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut fields = body
        .and_then(|body| body.as_object().cloned())
        .unwrap_or_default();
    fields
        .entry("reasonCode")
        .or_insert_with(|| "CUSTOMER_REQUEST".into());
    fields
        .entry("reason")
        .or_insert_with(|| "The merchant asked for it".into());
    service
        .send(
            service
                .client()
                .post(format!("{}/merchants/{merchant}/api-keys", service.service))
                .header("content-type", "application/json")
                .header("x-jaypay-staff", support::MERCHANT_STAFF)
                .body(Value::Object(fields).to_string()),
        )
        .await
}

async fn paid(service: &Payment) -> Paid {
    let merchant = service
        .jaypay
        .merchant_with_account("KB", &account_number());
    paid_to(service, &merchant).await
}

async fn paid_to(service: &Payment, merchant: &str) -> Paid {
    let payer = service.jaypay.member_with_balance(1_000_000);
    let answer = service
        .pay(&payment(
            &request_id(),
            &payer,
            merchant,
            &PRICE.to_string(),
        ))
        .await;
    assert_eq!(answer["paymentStatus"], "PAID", "{answer}");
    let (status, key) = issued(service, merchant, None).await;
    assert_eq!(status, StatusCode::OK, "{key}");
    Paid {
        payer,
        merchant: merchant.to_owned(),
        credential: key["key"].as_str().unwrap().to_owned(),
        payment_id: answer["paymentId"].as_i64().unwrap(),
    }
}

async fn refund_by_key(
    service: &Payment,
    credential: &str,
    payment_id: i64,
    body: Value,
) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!("{}/payments/{payment_id}/refunds", service.service))
                .header("content-type", "application/json")
                .header("Idempotency-Key", idempotency())
                .bearer_auth(credential)
                .body(body.to_string()),
        )
        .await
}

async fn refund_by_staff(
    service: &Payment,
    staff: &str,
    payment_id: i64,
    body: Value,
) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!("{}/payments/{payment_id}/refunds", service.service))
                .header("content-type", "application/json")
                .header("Idempotency-Key", idempotency())
                .header("x-jaypay-staff", staff)
                .body(body.to_string()),
        )
        .await
}

async fn staff_posts(
    service: &Payment,
    staff: Option<&str>,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = service
        .client()
        .post(format!("{}{path}", service.service))
        .header("content-type", "application/json")
        .body(body.to_string());
    if let Some(staff) = staff {
        request = request.header("x-jaypay-staff", staff);
    }
    service.send(request).await
}

async fn controls_changed(
    service: &Payment,
    staff: Option<&str>,
    merchant: &str,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = service
        .client()
        .put(format!(
            "{}/merchants/{merchant}/refund-controls",
            service.service
        ))
        .header("content-type", "application/json")
        .body(body.to_string());
    if let Some(staff) = staff {
        request = request.header("x-jaypay-staff", staff);
    }
    service.send(request).await
}

async fn limited(service: &Payment, merchant: &str, amount: Option<i64>, count: Option<i64>) {
    let (status, answer) = controls_changed(
        service,
        Some(OPERATOR),
        merchant,
        json!({
            "refundsEnabled": true,
            "dailyAmountLimit": amount,
            "dailyCountLimit": count,
            "reasonCode": "CUSTOMER_REQUEST",
            "reason": "the merchant asked for a limit",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

async fn refundable(service: &Payment, merchant: &str, payment_id: i64) -> i64 {
    let (status, list) = service
        .send(
            service
                .client()
                .get(format!("{}/merchants/{merchant}/payments", service.service))
                .header("x-jaypay-staff", OPERATOR),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list["payments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["paymentId"] == payment_id)
        .unwrap()["refundableAmount"]
        .as_i64()
        .unwrap()
}

#[tokio::test]
async fn staff_switch_the_refunds_of_a_merchant_off_with_a_reason_that_the_changes_keep() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let off = json!({
        "refundsEnabled": false,
        "dailyAmountLimit": null,
        "dailyCountLimit": null,
        "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
        "reason": "the merchant reported a stolen key",
        "reference": "ticket-41",
    });

    let (status, answer) = controls_changed(&service, None, &paid.merchant, off.clone()).await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::FORBIDDEN, &json!("STAFF_NOT_NAMED"))
    );
    let mut no_reason = off.clone();
    no_reason["reasonCode"] = Value::Null;
    let (status, answer) =
        controls_changed(&service, Some(OPERATOR), &paid.merchant, no_reason).await;
    assert_eq!(
        (status, &answer["error"]),
        (
            StatusCode::BAD_REQUEST,
            &json!("REVIEW_REASON_CODE_UNKNOWN")
        )
    );
    for (field, value) in [
        ("dailyAmountLimit", json!(-1)),
        ("dailyAmountLimit", json!(1.5)),
        ("dailyCountLimit", json!(-1)),
        ("refundsEnabled", json!("no")),
    ] {
        let mut wrong = off.clone();
        wrong[field] = value;
        let (status, answer) =
            controls_changed(&service, Some(OPERATOR), &paid.merchant, wrong).await;
        assert_eq!(
            (status, &answer["error"]),
            (StatusCode::BAD_REQUEST, &json!("INVALID_REFUND_CONTROLS")),
            "{field}"
        );
    }
    let (status, controls) = service
        .get(&format!("/merchants/{}/refund-controls", paid.merchant))
        .await;
    assert_eq!(status, StatusCode::OK, "{controls}");
    assert_eq!(
        controls,
        json!({"merchantId": paid.merchant, "refundsEnabled": true, "dailyAmountLimit": null, "dailyCountLimit": null})
    );

    let (status, controls) =
        controls_changed(&service, Some(OPERATOR), &paid.merchant, off.clone()).await;
    assert_eq!(status, StatusCode::OK, "{controls}");
    assert_eq!(controls["refundsEnabled"], false);
    let (status, answer) = refund_by_key(
        &service,
        &paid.credential,
        paid.payment_id,
        json!({"amount": 100, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::CONFLICT, &json!("REFUNDS_DISABLED"))
    );
    let (status, answer) = refund_by_staff(
        &service,
        OPERATOR,
        paid.payment_id,
        json!({"amount": 100, "reason": "DUPLICATE", "memo": "the customer called"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(answer["refundStatus"], "SUCCEEDED");

    let (status, changes) = service
        .send(
            service
                .client()
                .get(format!(
                    "{}/merchants/{}/refund-controls/changes",
                    service.service, paid.merchant
                ))
                .header("x-jaypay-staff", SECOND_OPERATOR),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{changes}");
    let change = &changes["changes"][0];
    assert_eq!(
        (
            &change["refundsEnabledBefore"],
            &change["refundsEnabled"],
            &change["changedBy"],
            &change["staff"],
            &change["reasonCode"],
            &change["reference"],
        ),
        (
            &json!(true),
            &json!(false),
            &json!("STAFF"),
            &json!(OPERATOR),
            &json!("CONFIRMED_WITH_THE_OTHER_SIDE"),
            &json!("ticket-41"),
        ),
        "{changes}"
    );
    let (status, _) = service
        .get(&format!(
            "/merchants/{}/refund-controls/changes",
            paid.merchant
        ))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        sqlx::query("UPDATE merchant_refund_control_change SET reason = 'other'")
            .execute(service.database.pool())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_refund_over_the_limit_of_a_day_waits_for_an_operator_who_did_not_ask_for_it() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    limited(&service, &paid.merchant, Some(3000), None).await;

    let (status, first) = refund_by_key(
        &service,
        &paid.credential,
        paid.payment_id,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    assert_eq!(first["refundStatus"], "SUCCEEDED");
    let (status, waiting) = refund_by_key(
        &service,
        &paid.credential,
        paid.payment_id,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{waiting}");
    assert_eq!(
        (&waiting["refundStatus"], &waiting["approvalReason"]),
        (&json!("AWAITING_APPROVAL"), &json!("DAILY_AMOUNT_LIMIT"))
    );
    assert_eq!(
        refundable(&service, &paid.merchant, paid.payment_id).await,
        PRICE - 4000
    );
    let waiting_id = waiting["refundId"].as_i64().unwrap();
    let (_, listed) = service
        .get("/settlement/refunds?status=AWAITING_APPROVAL")
        .await;
    assert_eq!(listed["refunds"][0]["refundId"], waiting_id, "{listed}");
    let metrics = Metrics::default();
    let gauges = payment_service::RefundGauges::new(&metrics);
    payment_service::sweep_refunds_once(&service.payments, &gauges).await;
    assert!(
        metrics
            .encode()
            .lines()
            .any(|line| line == "jaypay_refunds_awaiting_approval 1"),
        "{}",
        metrics.encode()
    );
    assert_eq!(
        status_of_refund(&service, waiting_id).await,
        "AWAITING_APPROVAL"
    );

    let (status, by_operator) = refund_by_staff(
        &service,
        OPERATOR,
        paid.payment_id,
        json!({"amount": 1500, "reason": "DUPLICATE", "memo": "asked by phone"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{by_operator}");
    assert_eq!(by_operator["refundStatus"], "AWAITING_APPROVAL");
    let by_operator_id = by_operator["refundId"].as_i64().unwrap();
    let decision =
        json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "the customer showed the receipt"});
    let (status, answer) = staff_posts(
        &service,
        Some(OPERATOR),
        &format!("/settlement/refunds/{by_operator_id}/approve"),
        decision.clone(),
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::CONFLICT, &json!("REFUND_APPROVER_IS_REQUESTER"))
    );
    let (status, answer) = staff_posts(
        &service,
        None,
        &format!("/settlement/refunds/{by_operator_id}/approve"),
        decision.clone(),
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::FORBIDDEN, &json!("STAFF_NOT_NAMED"))
    );
    let (status, approved) = staff_posts(
        &service,
        Some(SECOND_OPERATOR),
        &format!("/settlement/refunds/{by_operator_id}/approve"),
        decision.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["refundStatus"], "SUCCEEDED");

    let (status, refused) = staff_posts(
        &service,
        Some(OPERATOR),
        &format!("/settlement/refunds/{waiting_id}/refuse"),
        json!({"reasonCode": "OTHER", "reason": "the merchant could not show the order"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{refused}");
    assert_eq!(
        (&refused["refundStatus"], &refused["refusalReason"]),
        (&json!("REFUSED"), &json!("REFUSED_BY_APPROVER"))
    );
    assert_eq!(
        refundable(&service, &paid.merchant, paid.payment_id).await,
        PRICE - 3500
    );
    let (status, answer) = staff_posts(
        &service,
        Some(SECOND_OPERATOR),
        &format!("/settlement/refunds/{waiting_id}/approve"),
        decision,
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::CONFLICT, &json!("REFUND_NOT_WAITING"))
    );

    let approvals: Vec<(i64, String, String, String, i64)> = sqlx::query_as(
        "SELECT refund_id, requester, staff, decision, amount FROM refund_approval ORDER BY approval_id",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap();
    assert_eq!(
        approvals,
        vec![
            (
                by_operator_id,
                OPERATOR.to_owned(),
                SECOND_OPERATOR.to_owned(),
                "APPROVED".to_owned(),
                1500
            ),
            (
                waiting_id,
                waiting["requester"].as_str().unwrap().to_owned(),
                OPERATOR.to_owned(),
                "REFUSED".to_owned(),
                2000
            ),
        ]
    );
    assert!(
        sqlx::query("DELETE FROM refund_approval")
            .execute(service.database.pool())
            .await
            .is_err()
    );

    let (status, seen) = service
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
    assert_eq!(status, StatusCode::OK, "{seen}");
    let shown = seen["refunds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|refund| refund["refundId"] == by_operator_id)
        .unwrap();
    assert_eq!(
        (&shown["requesterKind"], &shown["requester"]),
        (&json!("STAFF"), &Value::Null),
        "{seen}"
    );
    assert!(!seen.to_string().contains(OPERATOR), "{seen}");
}

#[tokio::test]
async fn refunds_sent_at_once_never_go_over_the_count_of_a_day() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    limited(&service, &paid.merchant, None, Some(2)).await;
    let together = 6;
    let barrier = Arc::new(Barrier::new(together));
    let service = Arc::new(service);
    let mut sent = Vec::new();
    for _ in 0..together {
        let barrier = barrier.clone();
        let service = service.clone();
        let credential = paid.credential.clone();
        let payment_id = paid.payment_id;
        sent.push(tokio::spawn(async move {
            barrier.wait().await;
            refund_by_key(
                &service,
                &credential,
                payment_id,
                json!({"amount": 100, "reason": "DUPLICATE"}),
            )
            .await
        }));
    }
    let mut statuses = Vec::new();
    for sent in sent {
        let (status, answer) = sent.await.unwrap();
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        statuses.push(answer["refundStatus"].as_str().unwrap().to_owned());
    }
    statuses.sort();
    assert_eq!(
        statuses,
        vec![
            "AWAITING_APPROVAL",
            "AWAITING_APPROVAL",
            "AWAITING_APPROVAL",
            "AWAITING_APPROVAL",
            "SUCCEEDED",
            "SUCCEEDED"
        ]
    );
}

#[tokio::test]
async fn a_key_refunds_only_with_the_refund_scope_and_a_key_issued_before_scopes_keeps_every_one() {
    let service = Payment::start().await;
    let paid = paid(&service).await;
    let (status, key) = issued(&service, &paid.merchant, None).await;
    assert_eq!(status, StatusCode::OK, "{key}");
    assert_eq!(key["scopes"], json!(["CHECKOUT", "READ", "REFUND"]));
    for wrong in [
        json!({"scopes": []}),
        json!({"scopes": ["WRITE"]}),
        json!({"scopes": "READ"}),
    ] {
        let (status, answer) = issued(&service, &paid.merchant, Some(wrong.clone())).await;
        assert_eq!(
            (status, &answer["error"]),
            (StatusCode::BAD_REQUEST, &json!("INVALID_SCOPES")),
            "{wrong}"
        );
    }
    let (status, reader) = issued(
        &service,
        &paid.merchant,
        Some(json!({"scopes": ["READ", "CHECKOUT"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reader}");
    assert_eq!(reader["scopes"], json!(["CHECKOUT", "READ"]));
    let reader = reader["key"].as_str().unwrap();
    let (status, answer) = refund_by_key(
        &service,
        reader,
        paid.payment_id,
        json!({"amount": 100, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::FORBIDDEN, &json!("API_KEY_SCOPE_MISSING"))
    );
    let (status, listed) = service
        .send(
            service
                .client()
                .get(format!(
                    "{}/payments/{}/refunds",
                    service.service, paid.payment_id
                ))
                .bearer_auth(reader),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let (status, refunder) = issued(
        &service,
        &paid.merchant,
        Some(json!({"scopes": ["REFUND"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{refunder}");
    let refunder = refunder["key"].as_str().unwrap();
    let (status, answer) = service
        .send(
            service
                .client()
                .post(format!("{}/checkout/sessions", service.service))
                .bearer_auth(refunder)
                .json(&json!({"orderId": "o-1", "orderName": "tea", "amount": 100, "returnUrl": "https://shop.example/back"})),
        )
        .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::FORBIDDEN, &json!("API_KEY_SCOPE_MISSING"))
    );
    let (status, answer) = service
        .send(
            service
                .client()
                .get(format!(
                    "{}/merchants/{}/refunds",
                    service.service, paid.merchant
                ))
                .bearer_auth(refunder),
        )
        .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::FORBIDDEN, &json!("API_KEY_SCOPE_MISSING"))
    );
    let (status, answer) = refund_by_key(
        &service,
        refunder,
        paid.payment_id,
        json!({"amount": 100, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");

    let digest = Uuid::new_v4().as_bytes().to_vec();
    let prefix = Uuid::new_v4().simple().to_string()[..8].to_owned();
    let scopes: Vec<String> = sqlx::query_scalar(
        "INSERT INTO merchant_api_key (merchant_id, key_prefix, key_hash, created_at) \
         VALUES ($1, $2, $3, now()) RETURNING scopes",
    )
    .bind(paid.merchant.parse::<i64>().unwrap())
    .bind(prefix)
    .bind(digest)
    .fetch_one(service.database.pool())
    .await
    .unwrap();
    assert_eq!(scopes, vec!["CHECKOUT", "READ", "REFUND"]);
}

#[tokio::test]
async fn an_operator_refunds_past_the_window_or_to_a_payer_without_a_wallet_only_with_a_reference()
{
    let service = Payment::start().await;
    let paid = paid(&service).await;
    sqlx::query(
        "UPDATE payment SET approved_at = now() - interval '181 days', \
         requested_at = now() - interval '181 days' WHERE payment_id = $1",
    )
    .bind(paid.payment_id)
    .execute(service.database.pool())
    .await
    .unwrap();
    let (status, answer) = refund_by_staff(
        &service,
        OPERATOR,
        paid.payment_id,
        json!({"amount": 100, "reason": "FRAUDULENT", "memo": "card stolen"}),
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::CONFLICT, &json!("REFUND_EVIDENCE_REQUIRED"))
    );
    let (status, answer) = refund_by_staff(
        &service,
        OPERATOR,
        paid.payment_id,
        json!({"amount": 100, "reason": "FRAUDULENT", "memo": "card stolen", "reference": "r".repeat(201)}),
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::BAD_REQUEST, &json!("INVALID_REFERENCE"))
    );
    let (status, answer) = refund_by_staff(
        &service,
        OPERATOR,
        paid.payment_id,
        json!({"amount": 100, "reason": "FRAUDULENT", "memo": "card stolen", "reference": "police-report-9"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(
        (&answer["refundStatus"], &answer["reference"]),
        (&json!("SUCCEEDED"), &json!("police-report-9"))
    );

    let later = paid_to(&service, &paid.merchant).await;
    service.jaypay.with(|ledger| {
        ledger.payers_without_wallet.insert(later.payer.clone());
    });
    let (status, answer) = refund_by_key(
        &service,
        &later.credential,
        later.payment_id,
        json!({"amount": 1000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(answer["refundStatus"], "NO_WALLET_TO_RECEIVE");
    let refund_id = answer["refundId"].as_i64().unwrap();
    for action in ["close", "ask-again"] {
        let (status, answer) = staff_posts(
            &service,
            Some(OPERATOR),
            &format!("/settlement/refunds/{refund_id}/{action}"),
            json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "the payer closed the account"}),
        )
        .await;
        assert_eq!(
            (status, &answer["error"]),
            (StatusCode::CONFLICT, &json!("REFUND_EVIDENCE_REQUIRED")),
            "{action}"
        );
    }
    let (status, closed) = staff_posts(
        &service,
        Some(OPERATOR),
        &format!("/settlement/refunds/{refund_id}/close"),
        json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "the payer closed the account", "reference": "call-2026-12-07"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(closed["refusalReason"], "CLOSED_BY_STAFF");
}

async fn status_of_refund(service: &Payment, refund_id: i64) -> String {
    sqlx::query_scalar("SELECT refund_status FROM refund WHERE refund_id = $1")
        .bind(refund_id)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}
