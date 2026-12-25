mod support;

use jaypay_id::{PaymentPublicId, PayoutPublicId, RefundPublicId};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, payment, request_id};
use uuid::Uuid;

const STAFF: &str = "operator-1";

fn text(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("{value} is no text"))
}

async fn stored(service: &Payment, sql: &'static str, id: i64) -> Option<Uuid> {
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

async fn key_of(service: &Payment, merchant: &str) -> String {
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
    text(&issued["key"]).to_owned()
}

async fn refund(service: &Payment, payment_id: i64, key: &str) -> Value {
    let (status, answer) = service
        .send(
            service
                .client()
                .post(format!("{}/payments/{payment_id}/refunds", service.service))
                .header("content-type", "application/json")
                .header("x-jaypay-staff", STAFF)
                .header("Idempotency-Key", key)
                .body(
                    json!({"amount": 100, "reason": "DUPLICATE", "memo": "Paid twice"}).to_string(),
                ),
        )
        .await;
    assert!(status.is_success(), "{status} {answer}");
    answer
}

async fn as_merchant(service: &Payment, credential: &str, path: &str) -> Value {
    let (status, answer) = service
        .send(
            service
                .client()
                .get(format!("{}{path}", service.service))
                .bearer_auth(credential),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

async fn read(service: &Payment, path: &str) -> Value {
    let (status, answer) = service.get(path).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_payment_gets_a_public_id_that_every_answer_with_it_carries() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    let credential = key_of(&service, &merchant).await;

    let paid = service
        .pay(&payment(&request_id(), &payer, &merchant, "1000"))
        .await;

    let payment_id = paid["paymentId"].as_i64().unwrap();
    let public_id: PaymentPublicId = text(&paid["publicId"]).parse().unwrap();
    assert!(text(&paid["publicId"]).starts_with("pay_"), "{paid}");
    assert_eq!(
        stored(
            &service,
            "SELECT public_id FROM payment WHERE payment_id = $1",
            payment_id
        )
        .await,
        Some(public_id.as_uuid())
    );
    let history = read(&service, &format!("/payment/history/{payer}")).await;
    assert_eq!(
        history["payments"][0]["publicId"], paid["publicId"],
        "{history}"
    );
    let payable = read(&service, "/payment/normal-status").await;
    assert_eq!(
        payable["payments"][0]["publicId"], paid["publicId"],
        "{payable}"
    );
    let received = as_merchant(
        &service,
        &credential,
        &format!("/merchants/{merchant}/payments"),
    )
    .await;
    assert_eq!(
        received["payments"][0]["publicId"], paid["publicId"],
        "{received}"
    );
    let unpaid = read(&service, "/settlement/unpaid-payments").await;
    assert_eq!(
        unpaid["payments"][0]["publicId"], paid["publicId"],
        "{unpaid}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payment_sent_again_keeps_the_public_id_of_its_first_request() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    let body = payment(&request_id(), &payer, &merchant, "1000");

    let first = service.pay(&body).await;
    let again = service.pay(&body).await;

    assert_eq!(again["paymentId"], first["paymentId"]);
    assert!(first["publicId"].is_string(), "{first}");
    assert_eq!(again["publicId"], first["publicId"], "{again}");
    assert_eq!(
        service.count("SELECT count(public_id) FROM payment").await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_refund_gets_a_public_id_and_keeps_it_when_it_is_asked_again() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    let credential = key_of(&service, &merchant).await;
    let paid = service
        .pay(&payment(&request_id(), &payer, &merchant, "1000"))
        .await;
    let payment_id = paid["paymentId"].as_i64().unwrap();
    let key = Uuid::new_v4().to_string();

    let first = refund(&service, payment_id, &key).await;
    let again = refund(&service, payment_id, &key).await;

    let public_id: RefundPublicId = text(&first["publicId"]).parse().unwrap();
    assert!(text(&first["publicId"]).starts_with("rfd_"), "{first}");
    assert_eq!(again["refundId"], first["refundId"], "{again}");
    assert_eq!(again["publicId"], first["publicId"], "{again}");
    assert_eq!(
        stored(
            &service,
            "SELECT public_id FROM refund WHERE refund_id = $1",
            first["refundId"].as_i64().unwrap()
        )
        .await,
        Some(public_id.as_uuid())
    );
    let of_payment = as_merchant(
        &service,
        &credential,
        &format!("/payments/{payment_id}/refunds"),
    )
    .await;
    assert_eq!(
        of_payment["refunds"][0]["publicId"], first["publicId"],
        "{of_payment}"
    );
    let of_merchant = as_merchant(
        &service,
        &credential,
        &format!("/merchants/{merchant}/refunds"),
    )
    .await;
    assert_eq!(
        of_merchant["refunds"][0]["publicId"], first["publicId"],
        "{of_merchant}"
    );
    let in_settlement = read(&service, "/settlement/refunds?status=SUCCEEDED").await;
    assert_eq!(
        in_settlement["refunds"][0]["publicId"], first["publicId"],
        "{in_settlement}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_payout_gets_a_public_id_and_a_second_run_leaves_it() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    let credential = key_of(&service, &merchant).await;
    service
        .pay(&payment(&request_id(), &payer, &merchant, "1000"))
        .await;

    service.settle().await;

    let listed = read(&service, "/settlement/payouts?status=PAID").await;
    let payout = &listed["payouts"][0];
    let public_id: PayoutPublicId = text(&payout["publicId"]).parse().unwrap();
    assert!(text(&payout["publicId"]).starts_with("po_"), "{payout}");
    assert_eq!(
        stored(
            &service,
            "SELECT public_id FROM payout WHERE payout_id = $1",
            payout["payoutId"].as_i64().unwrap()
        )
        .await,
        Some(public_id.as_uuid())
    );
    let of_merchant = as_merchant(
        &service,
        &credential,
        &format!("/merchants/{merchant}/payouts"),
    )
    .await;
    assert_eq!(
        of_merchant["payouts"][0]["publicId"], payout["publicId"],
        "{of_merchant}"
    );

    service.settle().await;

    let again = read(&service, "/settlement/payouts?status=PAID").await;
    assert_eq!(again["payouts"].as_array().unwrap().len(), 1, "{again}");
    assert_eq!(
        again["payouts"][0]["publicId"], payout["publicId"],
        "{again}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_the_release_before_writes_without_a_public_id_are_answered_with_null() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    let credential = key_of(&service, &merchant).await;
    let old_payments: Vec<i64> = sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at) \
         SELECT 'old-' || number, $1, $2, 1000, 300, 30, 970, 'PAID', now(), now() \
         FROM generate_series(1, 2) AS number RETURNING payment_id",
    )
    .bind(payer.parse::<i64>().unwrap())
    .bind(merchant.parse::<i64>().unwrap())
    .fetch_all(service.database.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
         merchant_share, reason, requester_kind, requester, refund_status, requested_at, concluded_at) \
         SELECT payment_id, franchise_id, request_membership_id, 'old-' || payment_id, 100, 3, 97, \
                'DUPLICATE', 'STAFF', 'manager-kim', 'SUCCEEDED', now(), now() FROM payment",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
    sqlx::query(
        "WITH old AS (INSERT INTO payout (request_id, merchant_id, amount, bank_name, \
                      bank_account_number, payout_status, requested_at, answered_at) \
                      SELECT 'settlement-' || payment_id, franchise_id, 970, 'jaybank', '100-1', \
                             'PAID', now(), now() FROM payment RETURNING payout_id, request_id) \
         INSERT INTO payout_payment (payout_id, payment_id, attempt) \
         SELECT payout_id, replace(request_id, 'settlement-', '')::bigint, 1 FROM old",
    )
    .execute(service.database.pool())
    .await
    .unwrap();

    let history = read(&service, &format!("/payment/history/{payer}")).await;
    let received = as_merchant(
        &service,
        &credential,
        &format!("/merchants/{merchant}/payments"),
    )
    .await;
    let refunds = as_merchant(
        &service,
        &credential,
        &format!("/merchants/{merchant}/refunds"),
    )
    .await;
    let payouts = read(&service, "/settlement/payouts?status=PAID").await;
    let paid_out = as_merchant(
        &service,
        &credential,
        &format!("/merchants/{merchant}/payouts"),
    )
    .await;

    for (rows, id) in [
        (&history["payments"], "paymentId"),
        (&received["payments"], "paymentId"),
        (&refunds["refunds"], "refundId"),
        (&payouts["payouts"], "payoutId"),
        (&paid_out["payouts"], "payoutId"),
    ] {
        let rows = rows.as_array().unwrap();
        assert_eq!(rows.len(), old_payments.len(), "{rows:?}");
        for row in rows {
            assert!(row[id].is_i64(), "{row}");
            assert!(row.as_object().unwrap().contains_key("publicId"), "{row}");
            assert_eq!(row["publicId"], Value::Null, "{row}");
        }
    }
    assert_eq!(
        service
            .count("SELECT count(*) FROM payment WHERE public_id IS NULL")
            .await,
        2
    );
}

async fn as_member_site(service: &Payment, member: &str, path: &str) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .get(format!("{}{path}", service.service))
                .header("x-jaypay-customer-site", "true")
                .header("x-jaypay-member-id", member),
        )
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_finds_its_payment_by_the_public_id_and_another_merchant_does_not() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    let other = service.jaypay.merchant_with_account("jaybank", "200-2");
    let credential = key_of(&service, &merchant).await;
    let other_credential = key_of(&service, &other).await;
    let paid = service
        .pay(&payment(&request_id(), &payer, &merchant, "1000"))
        .await;
    service
        .pay(&payment(&request_id(), &payer, &merchant, "2000"))
        .await;
    let public_id = text(&paid["publicId"]);
    let of_merchant = format!("/merchants/{merchant}/payments?publicId={public_id}");

    let found = as_merchant(&service, &credential, &of_merchant).await;
    let (status, on_the_site) = as_member_site(&service, &merchant, &of_merchant).await;

    assert_eq!(found["payments"].as_array().unwrap().len(), 1, "{found}");
    assert_eq!(found["payments"][0]["paymentId"], paid["paymentId"]);
    assert_eq!(found["payments"][0]["publicId"], paid["publicId"]);
    assert_eq!(found["nextBefore"], Value::Null, "{found}");
    assert_eq!(status, StatusCode::OK, "{on_the_site}");
    assert_eq!(on_the_site["payments"], found["payments"]);
    let elsewhere = as_merchant(
        &service,
        &other_credential,
        &format!("/merchants/{other}/payments?publicId={public_id}"),
    )
    .await;
    assert_eq!(elsewhere["payments"], json!([]), "{elsewhere}");
    let (status, with_another_key) = service
        .send(
            service
                .client()
                .get(format!("{}{of_merchant}", service.service))
                .bearer_auth(&other_credential),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{with_another_key}");
    assert_eq!(with_another_key["error"], "NOT_YOUR_MERCHANT");
    let (status, as_another_member) = as_member_site(&service, &other, &of_merchant).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{as_another_member}");
    assert_eq!(as_another_member["error"], "NOT_YOUR_MEMBERSHIP");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_search_by_public_id_refuses_anything_but_the_public_id_of_a_payment() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    let credential = key_of(&service, &merchant).await;
    let paid = service
        .pay(&payment(&request_id(), &payer, &merchant, "1000"))
        .await;
    let refunded = refund(
        &service,
        paid["paymentId"].as_i64().unwrap(),
        &Uuid::new_v4().to_string(),
    )
    .await;
    let public_id = text(&paid["publicId"]).to_owned();

    for asked in [
        paid["paymentId"].to_string(),
        text(&refunded["publicId"]).to_owned(),
        format!("pay_{}", Uuid::new_v4().simple()),
        format!("%20{public_id}"),
        format!("{public_id}&publicId={public_id}"),
    ] {
        let (status, refused) = service
            .send(
                service
                    .client()
                    .get(format!(
                        "{}/merchants/{merchant}/payments?publicId={asked}",
                        service.service
                    ))
                    .bearer_auth(&credential),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{asked} {refused}");
        assert_eq!(refused["error"], "INVALID_PUBLIC_ID", "{asked}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_and_a_payout_carry_the_public_id_of_the_payment_they_cover() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    let credential = key_of(&service, &merchant).await;
    let refunded_payment = service
        .pay(&payment(&request_id(), &payer, &merchant, "1000"))
        .await;
    let payment_id = refunded_payment["paymentId"].as_i64().unwrap();

    let asked = refund(&service, payment_id, &Uuid::new_v4().to_string()).await;

    assert_eq!(
        asked["paymentPublicId"], refunded_payment["publicId"],
        "{asked}"
    );
    let of_payment = as_merchant(
        &service,
        &credential,
        &format!("/payments/{payment_id}/refunds"),
    )
    .await;
    let of_merchant = as_merchant(
        &service,
        &credential,
        &format!("/merchants/{merchant}/refunds"),
    )
    .await;
    let in_settlement = read(&service, "/settlement/refunds?status=SUCCEEDED").await;
    for listed in [&of_payment, &of_merchant, &in_settlement] {
        assert_eq!(
            listed["refunds"][0]["paymentPublicId"], refunded_payment["publicId"],
            "{listed}"
        );
    }

    let paid_out_payment = service
        .pay(&payment(&request_id(), &payer, &merchant, "2000"))
        .await;
    service.settle().await;

    let paid_out = as_merchant(
        &service,
        &credential,
        &format!("/merchants/{merchant}/payouts"),
    )
    .await;
    let covered = paid_out["payouts"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|payout| payout["payments"].as_array().unwrap().clone())
        .collect::<Vec<_>>();
    assert!(
        covered.iter().any(
            |payment| payment["paymentId"] == paid_out_payment["paymentId"]
                && payment["publicId"] == paid_out_payment["publicId"]
        ),
        "{paid_out}"
    );
}
