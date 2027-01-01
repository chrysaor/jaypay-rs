mod support;

use jaypay_common::instant;
use reqwest::{RequestBuilder, StatusCode};
use serde_json::Value;
use support::{Payment, error, payment, request_id};
use uuid::Uuid;

const SITE: &str = "x-jaypay-customer-site";
const MEMBER: &str = "x-jaypay-member-id";
const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const RETURN_URL: &str = "https://shop.example/orders/done";

async fn issue(service: &Payment, merchant: &str) -> Value {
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
    issued
}

async fn credential(service: &Payment, merchant: &str) -> String {
    issue(service, merchant).await["key"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn never_issued(credential: &str) -> String {
    let (prefix, random) = credential.split_at(3);
    format!("{prefix}{}", random.chars().rev().collect::<String>())
}

fn get(service: &Payment, path: &str) -> RequestBuilder {
    service.client().get(format!("{}{path}", service.service))
}

async fn read(service: &Payment, request: RequestBuilder) -> Value {
    let (status, body) = service.send(request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn received(service: &Payment, merchant: &str, query: &[(&str, &str)]) -> Value {
    read(
        service,
        get(service, &format!("/merchants/{merchant}/payments")).query(query),
    )
    .await
}

async fn received_ids(service: &Payment, merchant: &str, query: &[(&str, &str)]) -> Vec<i64> {
    ids(
        &received(service, merchant, query).await["payments"],
        "paymentId",
    )
}

async fn summary(service: &Payment, merchant: &str, query: &[(&str, &str)]) -> Value {
    read(
        service,
        get(service, &format!("/merchants/{merchant}/payments/summary")).query(query),
    )
    .await
}

async fn payouts(service: &Payment, merchant: &str, query: &[(&str, &str)]) -> Value {
    read(
        service,
        get(service, &format!("/merchants/{merchant}/payouts")).query(query),
    )
    .await
}

fn ids(list: &Value, field: &str) -> Vec<i64> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| item[field].as_i64().unwrap())
        .collect()
}

async fn refused(
    service: &Payment,
    merchant: &str,
    path: &str,
    query: &[(&str, &str)],
) -> (StatusCode, String) {
    let (status, body) = service
        .send(get(service, &format!("/merchants/{merchant}{path}")).query(query))
        .await;
    (status, error(&body).to_owned())
}

async fn insert(service: &Payment, merchant: &str, status: &str, price: i64, ago: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at) \
         VALUES ($1, 7, $2, $3, 300, $3 * 3 / 100, $3 - $3 * 3 / 100, $4, \
                 now() - make_interval(mins => $5), \
                 CASE WHEN $4 IN ('PAID', 'SETTLED') THEN now() - make_interval(mins => $5) + interval '1 second' END) \
         RETURNING payment_id",
    )
    .bind(request_id())
    .bind(merchant.parse::<i64>().unwrap())
    .bind(price)
    .bind(status)
    .bind(i32::try_from(ago).unwrap())
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

async fn order_of(service: &Payment, payment_id: i64, order_id: &str, amount: i64) {
    sqlx::query(
        "INSERT INTO checkout_session (session_id, merchant_id, order_id, order_name, amount, return_url, created_at, expires_at) \
         SELECT request_id, franchise_id, $2, 'Two cups of coffee', $3, $4, now(), now() + interval '15 minutes' \
         FROM payment WHERE payment_id = $1",
    )
    .bind(payment_id)
    .bind(order_id)
    .bind(amount)
    .bind(RETURN_URL)
    .execute(service.database.pool())
    .await
    .unwrap();
    sqlx::query(
        "UPDATE payment SET order_id = checkout_session.order_id FROM checkout_session \
         WHERE payment.payment_id = $1 AND checkout_session.session_id = payment.request_id \
           AND checkout_session.merchant_id = payment.franchise_id \
           AND checkout_session.amount = payment.request_price",
    )
    .bind(payment_id)
    .execute(service.database.pool())
    .await
    .unwrap();
}

async fn pay(service: &Payment, payer: &str, merchant: &str, price: &str) -> i64 {
    service
        .pay(&payment(&request_id(), payer, merchant, price))
        .await["paymentId"]
        .as_i64()
        .unwrap()
}

async fn checkout(
    service: &Payment,
    credential: &str,
    payer: &str,
    order_id: &str,
    amount: i64,
) -> i64 {
    let session = read(
        service,
        service
            .client()
            .post(format!("{}/checkout/sessions", service.service))
            .bearer_auth(credential)
            .header("content-type", "application/json")
            .body(format!(
                r#"{{"orderId":"{order_id}","amount":{amount},"orderName":"Two cups of coffee","returnUrl":"{RETURN_URL}"}}"#
            )),
    )
    .await;
    let approved = read(
        service,
        service
            .client()
            .post(format!(
                "{}/payment/checkout/{}/approve",
                service.service,
                session["sessionId"].as_str().unwrap()
            ))
            .header("content-type", "application/json")
            .body(format!(r#"{{"membershipId":"{payer}"}}"#)),
    )
    .await;
    approved["paymentId"].as_i64().unwrap()
}

async fn switch_off(service: &Payment, merchant: &str) {
    let (status, body) = service
        .change_merchant(
            &format!("/merchants/{merchant}"),
            r#"{"feeRateBasisPoints":250,"merchantStatus":"SUSPENDED"}"#,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn sum(payments: &[Value], field: &str, statuses: &[&str]) -> i64 {
    payments
        .iter()
        .filter(|payment| statuses.contains(&payment["paymentStatus"].as_str().unwrap()))
        .map(|payment| payment[field].as_i64().unwrap())
        .sum()
}

#[tokio::test]
async fn a_merchant_lists_the_payments_it_received_newest_first_with_the_order_and_the_fee() {
    let service = Payment::start().await;
    let merchant = service.merchant_with_account(ACCOUNT.0, ACCOUNT.1).await;
    let other = service.merchant().await;
    let payer = service.jaypay.member_with_balance(100_000);
    let own = credential(&service, &merchant).await;

    let settled = pay(&service, &payer, &merchant, "10000").await;
    service.settle().await;
    let ordered = checkout(&service, &own, &payer, "order-281", 3000).await;
    pay(&service, &payer, &other, "500").await;

    let listed = read(
        &service,
        get(&service, &format!("/merchants/{merchant}/payments")).bearer_auth(&own),
    )
    .await;

    assert_eq!(listed["nextBefore"], Value::Null, "{listed}");
    let payments = listed["payments"].as_array().unwrap();
    assert_eq!(ids(&listed["payments"], "paymentId"), [ordered, settled]);
    let newest = &payments[0];
    assert_eq!(newest["orderId"], "order-281");
    assert_eq!(newest["amount"], 3000);
    assert_eq!(newest["feeRateBasisPoints"], 250);
    assert_eq!(newest["fee"], 75);
    assert_eq!(newest["payout"], 2925);
    assert_eq!(newest["paymentStatus"], "PAID");
    assert_eq!(newest["unpaidReason"], "NOT_TRIED");
    assert!(newest["requestedAt"].is_string(), "{newest}");
    assert!(newest["approvedAt"].is_string(), "{newest}");
    let oldest = &payments[1];
    assert_eq!(oldest["orderId"], Value::Null);
    assert_eq!(oldest["amount"], 10000);
    assert_eq!(oldest["fee"], 250);
    assert_eq!(oldest["payout"], 9750);
    assert_eq!(oldest["paymentStatus"], "SETTLED");
    assert_eq!(oldest["unpaidReason"], Value::Null);
    assert_eq!(oldest["refundedAmount"], 0);
    assert_eq!(oldest["refundableAmount"], 10000);
    let mut fields = oldest.as_object().unwrap().keys().collect::<Vec<_>>();
    fields.sort();
    assert_eq!(
        fields,
        [
            "amount",
            "approvedAt",
            "confirmation",
            "fee",
            "feeRateBasisPoints",
            "orderId",
            "paymentId",
            "paymentStatus",
            "payout",
            "publicId",
            "refundableAmount",
            "refundedAmount",
            "requestId",
            "requestedAt",
            "sweepAttempts",
            "unpaidReason"
        ]
    );
}

#[tokio::test]
async fn filters_the_payments_by_period_status_and_order_id() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let paid = insert(&service, &merchant, "PAID", 1000, 300).await;
    let settled = insert(&service, &merchant, "SETTLED", 2000, 200).await;
    let failed = insert(&service, &merchant, "FAILED", 3000, 100).await;
    let requested = insert(&service, &merchant, "REQUESTED", 4000, 10).await;
    let another_amount = insert(&service, &merchant, "PAID", 5000, 5).await;
    order_of(&service, paid, "order-a", 1000).await;
    order_of(&service, another_amount, "order-e", 4999).await;

    for (status, expected) in [
        ("PAID", vec![another_amount, paid]),
        ("SETTLED", vec![settled]),
        ("FAILED", vec![failed]),
        ("REQUESTED", vec![requested]),
    ] {
        assert_eq!(
            received_ids(&service, &merchant, &[("status", status)]).await,
            expected,
            "{status}"
        );
    }
    assert_eq!(
        refused(&service, &merchant, "/payments", &[("status", "paid")]).await,
        (StatusCode::BAD_REQUEST, "PAYMENT_STATUS_UNKNOWN".to_owned())
    );

    let all = received(&service, &merchant, &[]).await;
    let at = |id: i64| {
        all["payments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|payment| payment["paymentId"] == id)
            .unwrap()["requestedAt"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (from, to) = (at(settled), at(failed));
    assert_eq!(
        received_ids(&service, &merchant, &[("from", &from), ("to", &to)]).await,
        [settled]
    );
    assert_eq!(
        received_ids(&service, &merchant, &[("from", &from)]).await,
        [another_amount, requested, failed, settled]
    );
    assert_eq!(
        received_ids(&service, &merchant, &[("to", &to)]).await,
        [settled, paid]
    );
    assert_eq!(
        received_ids(
            &service,
            &merchant,
            &[
                ("from", "2020-01-01T09:00:00+09:00"),
                ("to", "2020-01-01T00:00:01Z")
            ]
        )
        .await,
        Vec::<i64>::new()
    );
    for period in [
        [("from", to.as_str()), ("to", from.as_str())],
        [("from", from.as_str()), ("to", from.as_str())],
        [("from", "yesterday"), ("to", to.as_str())],
    ] {
        assert_eq!(
            refused(&service, &merchant, "/payments", &period).await,
            (StatusCode::BAD_REQUEST, "INVALID_PERIOD".to_owned()),
            "{period:?}"
        );
    }

    assert_eq!(
        received_ids(&service, &merchant, &[("orderId", "order-a")]).await,
        [paid]
    );
    assert_eq!(
        received(&service, &merchant, &[("orderId", "order-a")]).await["payments"][0]["orderId"],
        "order-a"
    );
    assert_eq!(
        received_ids(&service, &merchant, &[("orderId", "order-e")]).await,
        Vec::<i64>::new()
    );
    assert_eq!(
        received_ids(
            &service,
            &merchant,
            &[("orderId", "order-a"), ("status", "SETTLED")]
        )
        .await,
        Vec::<i64>::new()
    );
    assert_eq!(
        refused(&service, &merchant, "/payments", &[("orderId", "order a")]).await,
        (StatusCode::BAD_REQUEST, "INVALID_ORDER_ID".to_owned())
    );
}

#[tokio::test]
async fn pages_the_payments_newest_first_from_a_cursor() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let mut inserted = Vec::new();
    for _ in 0..5 {
        inserted.push(insert(&service, &merchant, "PAID", 1000, 1).await);
    }
    inserted.reverse();

    let first = received(&service, &merchant, &[("size", "2")]).await;
    assert_eq!(ids(&first["payments"], "paymentId"), inserted[..2]);
    assert_eq!(first["nextBefore"], inserted[1]);
    let before = inserted[1].to_string();
    let second = received(&service, &merchant, &[("size", "2"), ("before", &before)]).await;
    assert_eq!(ids(&second["payments"], "paymentId"), inserted[2..4]);
    assert_eq!(second["nextBefore"], inserted[3]);
    let before = inserted[3].to_string();
    let last = received(&service, &merchant, &[("size", "2"), ("before", &before)]).await;
    assert_eq!(ids(&last["payments"], "paymentId"), inserted[4..]);
    assert_eq!(last["nextBefore"], Value::Null);

    let exactly = received(&service, &merchant, &[("size", "5")]).await;
    assert_eq!(ids(&exactly["payments"], "paymentId"), inserted);
    assert_eq!(exactly["nextBefore"], Value::Null);
    let one_short = received(&service, &merchant, &[("size", "4")]).await;
    assert_eq!(one_short["nextBefore"], inserted[3]);
    let before = inserted[4].to_string();
    let past_the_end = received(&service, &merchant, &[("before", &before)]).await;
    assert_eq!(past_the_end["payments"], Value::Array(vec![]));
    assert_eq!(past_the_end["nextBefore"], Value::Null);

    for query in [
        [("size", "0")],
        [("size", "201")],
        [("size", "ten")],
        [("before", "first")],
        [("before", "-1")],
    ] {
        assert_eq!(
            refused(&service, &merchant, "/payments", &query).await,
            (StatusCode::BAD_REQUEST, "INVALID_PAGE".to_owned()),
            "{query:?}"
        );
    }
    assert_eq!(
        refused(
            &service,
            &merchant,
            "/payments",
            &[("size", "2"), ("size", "3")]
        )
        .await,
        (StatusCode::BAD_REQUEST, "INVALID_PAGE".to_owned())
    );

    sqlx::query(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at) \
         SELECT gen_random_uuid()::text, 7, $1, 1000, 300, 30, 970, 'PAID', now(), now() \
         FROM generate_series(1, 46)",
    )
    .bind(merchant.parse::<i64>().unwrap())
    .execute(service.database.pool())
    .await
    .unwrap();
    let default = received(&service, &merchant, &[]).await;
    assert_eq!(default["payments"].as_array().unwrap().len(), 50);
    assert!(default["nextBefore"].is_i64(), "{}", default["nextBefore"]);
    let largest = received(&service, &merchant, &[("size", "200")]).await;
    assert_eq!(largest["payments"].as_array().unwrap().len(), 51);
    assert_eq!(largest["nextBefore"], Value::Null);
}

#[tokio::test]
async fn the_summary_of_a_period_adds_up_to_the_payments_listed_in_it() {
    let service = Payment::start().await;
    let merchant = service.merchant_with_account(ACCOUNT.0, ACCOUNT.1).await;
    let other = service.merchant().await;
    let payer = service.jaypay.member_with_balance(1_000_000);
    for price in ["10000", "3000", "777"] {
        pay(&service, &payer, &merchant, price).await;
    }
    service.settle().await;
    for price in ["5000", "1234"] {
        pay(&service, &payer, &merchant, price).await;
    }
    insert(&service, &merchant, "FAILED", 9000, 1).await;
    insert(&service, &merchant, "REQUESTED", 8000, 1).await;
    insert(&service, &merchant, "SETTLED", 7000, 24 * 60).await;
    pay(&service, &payer, &other, "4321").await;

    let whole = summary(&service, &merchant, &[]).await;
    assert_eq!(whole["merchantId"], merchant.as_str());
    assert_eq!(whole["count"], 6, "{whole}");
    assert_eq!(whole["sales"], 10000 + 3000 + 777 + 5000 + 1234 + 7000);
    assert_eq!(whole["notPaidOut"], 5000 + 1234 - 125 - 30);
    assert_eq!(whole["from"], Value::Null);
    assert_eq!(whole["to"], Value::Null);

    let listed = received(&service, &merchant, &[("size", "200")]).await;
    let payments = listed["payments"].as_array().unwrap();
    let sold = ["PAID", "SETTLED"];
    assert_eq!(
        whole["count"],
        payments
            .iter()
            .filter(|payment| sold.contains(&payment["paymentStatus"].as_str().unwrap()))
            .count()
    );
    assert_eq!(whole["sales"], sum(payments, "amount", &sold));
    assert_eq!(whole["fees"], sum(payments, "fee", &sold));
    assert_eq!(whole["paidOut"], sum(payments, "payout", &["SETTLED"]));
    assert_eq!(whole["notPaidOut"], sum(payments, "payout", &["PAID"]));
    assert_eq!(
        whole["sales"].as_i64().unwrap(),
        whole["paidOut"].as_i64().unwrap()
            + whole["fees"].as_i64().unwrap()
            + whole["notPaidOut"].as_i64().unwrap()
    );

    let times = || {
        payments
            .iter()
            .map(|payment| payment["requestedAt"].as_str().unwrap())
    };
    let oldest = times().min_by_key(|at| instant::parse(at)).unwrap();
    let from = times()
        .filter(|at| instant::parse(at) > instant::parse(oldest))
        .min_by_key(|at| instant::parse(at))
        .unwrap()
        .to_owned();
    let period = [("from", from.as_str())];
    let recent = summary(&service, &merchant, &period).await;
    assert_eq!(recent["from"], from.as_str());
    assert_eq!(recent["count"], 5, "{recent}");
    let listed = received(&service, &merchant, &period).await;
    let payments = listed["payments"].as_array().unwrap();
    assert_eq!(recent["sales"], sum(payments, "amount", &sold));
    assert_eq!(recent["fees"], sum(payments, "fee", &sold));
    assert_eq!(recent["paidOut"], sum(payments, "payout", &["SETTLED"]));
    assert_eq!(recent["notPaidOut"], sum(payments, "payout", &["PAID"]));
    assert_eq!(
        recent["sales"].as_i64().unwrap(),
        recent["paidOut"].as_i64().unwrap()
            + recent["fees"].as_i64().unwrap()
            + recent["notPaidOut"].as_i64().unwrap()
    );

    let nothing = summary(&service, &service.merchant().await, &[]).await;
    for field in ["count", "sales", "fees", "paidOut", "notPaidOut"] {
        assert_eq!(nothing[field], 0, "{field}");
    }
    assert_eq!(
        refused(&service, &merchant, "/payments/summary", &[("to", "never")]).await,
        (StatusCode::BAD_REQUEST, "INVALID_PERIOD".to_owned())
    );
}

#[tokio::test]
async fn a_paid_payment_that_is_not_paid_out_carries_its_reason_and_the_merchant_reads_that_it_is_switched_off()
 {
    let service = Payment::start().await;
    let merchant = service.merchant_whose_account_banking_lost().await;
    let payer = service.jaypay.member_with_balance(100_000);
    let own = credential(&service, &merchant).await;
    let waiting = pay(&service, &payer, &merchant, "10000").await;
    service.settle().await;

    let reason = |listed: Value| listed["payments"][0]["unpaidReason"].clone();
    let listed = received(&service, &merchant, &[]).await;
    assert_eq!(listed["payments"][0]["paymentId"], waiting);
    assert_eq!(reason(listed), "NOT_TRIED");

    let switched_on = read(
        &service,
        get(&service, &format!("/merchants/{merchant}")).bearer_auth(&own),
    )
    .await;
    assert_eq!(switched_on["merchantStatus"], "ACTIVE");

    switch_off(&service, &merchant).await;
    assert_eq!(
        reason(received(&service, &merchant, &[]).await),
        "MERCHANT_SWITCHED_OFF"
    );
    let switched_off = read(
        &service,
        get(&service, &format!("/merchants/{merchant}"))
            .header(SITE, "true")
            .header(MEMBER, &merchant),
    )
    .await;
    assert_eq!(switched_off["merchantStatus"], "SUSPENDED");
    assert_eq!(switched_off["merchantId"], merchant.as_str());
}

#[tokio::test]
async fn a_merchant_lists_its_payouts_with_the_account_the_status_and_the_payments() {
    let service = Payment::start().await;
    let merchant = service.merchant_with_account(ACCOUNT.0, ACCOUNT.1).await;
    let other = service.merchant_with_account("otherbank", "200-2").await;
    let payer = service.jaypay.member_with_balance(1_000_000);

    let paid = pay(&service, &payer, &merchant, "10000").await;
    pay(&service, &payer, &other, "4000").await;
    service.settle().await;
    service
        .jaypay
        .with(|ledger| ledger.refused_accounts.insert(ACCOUNT.1.to_owned()));
    let refused_payment = pay(&service, &payer, &merchant, "3000").await;
    service.settle().await;
    service.jaypay.with(|ledger| {
        ledger.refused_accounts.clear();
        ledger.silent_accounts.insert(ACCOUNT.1.to_owned())
    });
    let unconfirmed = pay(&service, &payer, &merchant, "2000").await;
    service.settle().await;

    let listed = payouts(&service, &merchant, &[]).await;
    assert_eq!(listed["nextBefore"], Value::Null, "{listed}");
    let all = listed["payouts"].as_array().unwrap();
    assert_eq!(all.len(), 3, "{listed}");
    let covered = |payout: &Value| ids(&payout["payments"], "paymentId");
    assert_eq!(
        all.iter().map(covered).collect::<Vec<_>>(),
        [
            vec![refused_payment, unconfirmed],
            vec![refused_payment],
            vec![paid]
        ]
    );
    for (payout, status, reason, refusal, amount) in [
        (
            &all[0],
            "UNCONFIRMED",
            Value::from("PAYOUT_UNCONFIRMED"),
            Value::Null,
            4875,
        ),
        (
            &all[1],
            "REFUSED",
            Value::from("PAYOUT_REFUSED"),
            Value::Null,
            2925,
        ),
        (&all[2], "PAID", Value::Null, Value::Null, 9750),
    ] {
        assert_eq!(payout["payoutStatus"], status, "{payout}");
        assert_eq!(payout["notPaidReason"], reason, "{payout}");
        assert_eq!(payout["refusalCode"], refusal, "{payout}");
        assert_eq!(payout["amount"], amount, "{payout}");
        assert!(payout["payoutDay"].is_string(), "{payout}");
        assert!(payout["requestedAt"].is_string(), "{payout}");
        assert_eq!(payout["payoutId"], Value::Null, "{payout}");
    }
    assert_eq!(
        all[2]["requestId"],
        format!("payout-batch-{}", service.batch_of(paid).await)
    );
    assert_eq!(all[0]["answeredAt"], Value::Null);
    assert!(all[1]["answeredAt"].is_string());
    assert!(all[2]["answeredAt"].is_string());

    let requests = |page: &Value| -> Vec<String> {
        page["payouts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|payout| payout["requestId"].as_str().unwrap().to_owned())
            .collect()
    };
    let batches = requests(&listed);
    let first = payouts(&service, &merchant, &[("size", "2")]).await;
    assert_eq!(requests(&first), batches[..2]);
    let before = batches[1].replacen("payout-", "", 1);
    assert_eq!(first["nextBefore"], before.as_str());
    let rest = payouts(&service, &merchant, &[("size", "2"), ("before", &before)]).await;
    assert_eq!(requests(&rest), batches[2..]);
    assert_eq!(rest["nextBefore"], Value::Null);

    let at = |index: usize| all[index]["requestedAt"].as_str().unwrap().to_owned();
    let (from, to) = (at(1), at(0));
    assert_eq!(
        requests(&payouts(&service, &merchant, &[("from", &from), ("to", &to)]).await),
        [batches[1].clone()]
    );
    assert_eq!(
        refused(
            &service,
            &merchant,
            "/payouts",
            &[("from", &to), ("to", &from)]
        )
        .await,
        (StatusCode::BAD_REQUEST, "INVALID_PERIOD".to_owned())
    );
    assert_eq!(
        refused(&service, &merchant, "/payouts", &[("size", "0")]).await,
        (StatusCode::BAD_REQUEST, "INVALID_PAGE".to_owned())
    );
}

#[tokio::test]
async fn only_the_merchant_and_staff_read_its_payments_payouts_and_status() {
    let service = Payment::start().await;
    let merchant = service.merchant_with_account(ACCOUNT.0, ACCOUNT.1).await;
    let other = service.merchant().await;
    let payer = service.jaypay.member_with_balance(100_000);
    pay(&service, &payer, &merchant, "10000").await;
    service.settle().await;
    let own = credential(&service, &merchant).await;
    let of_other = credential(&service, &other).await;
    let revoked_issue = issue(&service, &merchant).await;
    let revoked = revoked_issue["key"].as_str().unwrap().to_owned();
    let (status, body) = service
        .send(service.by_staff(service.client().delete(format!(
            "{}/merchants/{merchant}/api-keys/{}",
            service.service, revoked_issue["keyId"]
        ))))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    for path in ["/payments", "/payments/summary", "/payouts", ""] {
        let url = format!("/merchants/{merchant}{path}");
        let staff = read(&service, get(&service, &url)).await;
        let by_key = read(&service, get(&service, &url).bearer_auth(&own)).await;
        let mut by_member = read(
            &service,
            get(&service, &url)
                .header(SITE, "true")
                .header(MEMBER, &merchant),
        )
        .await;
        let mut by_console = read(
            &service,
            get(&service, &url)
                .header("x-jaypay-staff", "operator-kim")
                .bearer_auth(Uuid::new_v4().to_string()),
        )
        .await;
        if path.is_empty() {
            assert_eq!(by_key["representativeName"], Value::Null, "{by_key}");
            for named in [&mut by_member, &mut by_console] {
                assert_eq!(
                    named.as_object_mut().unwrap().remove("representativeName"),
                    Some(Value::String("Kim Representative".to_owned())),
                    "{url}"
                );
            }
        }
        assert_eq!(by_console, staff, "{url}");
        assert_eq!(by_key, staff, "{url}");
        assert_eq!(by_member, staff, "{url}");

        for (request, expected, refusal) in [
            (
                get(&service, &url).bearer_auth(&of_other),
                StatusCode::FORBIDDEN,
                "NOT_YOUR_MERCHANT",
            ),
            (
                get(&service, &url).bearer_auth(&revoked),
                StatusCode::UNAUTHORIZED,
                "INVALID_API_KEY",
            ),
            (
                get(&service, &url).bearer_auth(never_issued(&own)),
                StatusCode::UNAUTHORIZED,
                "INVALID_API_KEY",
            ),
            (
                get(&service, &url).bearer_auth(&own[..own.len() - 1]),
                StatusCode::UNAUTHORIZED,
                "INVALID_API_KEY",
            ),
            (
                get(&service, &url)
                    .header(SITE, "true")
                    .header(MEMBER, &other),
                StatusCode::FORBIDDEN,
                "NOT_YOUR_MEMBERSHIP",
            ),
            (
                get(&service, &url).header(SITE, "true"),
                StatusCode::FORBIDDEN,
                "NOT_YOUR_MEMBERSHIP",
            ),
        ] {
            let (status, body) = service.send(request).await;
            assert_eq!(status, expected, "{url} {body}");
            assert_eq!(error(&body), refusal, "{url} {body}");
        }
    }

    let (status, body) = service
        .send(get(&service, "/merchants/first/payments"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error(&body), "INVALID_MERCHANT_ID");
}

async fn waits(service: &Payment, merchant: &str, reason: &str, account: Option<i64>) {
    sqlx::query(
        "INSERT INTO payout_batch_wait (merchant_id, reason, since, amount, account_id) \
         VALUES ($1, $2, '2027-01-05T00:01:00Z', 9700, $3) \
         ON CONFLICT (merchant_id) DO UPDATE SET reason = EXCLUDED.reason, \
           account_id = EXCLUDED.account_id",
    )
    .bind(merchant.parse::<i64>().unwrap())
    .bind(reason)
    .bind(account)
    .execute(service.database.pool())
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_reads_which_payout_account_the_bank_takes_no_payout_to() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let of_the_merchant = || {
        get(&service, &format!("/merchants/{merchant}"))
            .header(SITE, "1")
            .header(MEMBER, &merchant)
    };

    let nothing_waits = read(&service, of_the_merchant()).await;
    assert!(
        nothing_waits.get("newPayoutAccountNeeded").is_none(),
        "{nothing_waits}"
    );

    for (reason, account) in [
        ("OVER_THE_MAXIMUM", Some(7)),
        ("NEW_ACCOUNT_NEEDED", None),
        ("A_REASON_OF_LATER", Some(7)),
    ] {
        waits(&service, &merchant, reason, account).await;
        let shown = read(&service, of_the_merchant()).await;
        assert!(shown.get("newPayoutAccountNeeded").is_none(), "{shown}");
    }

    waits(&service, &merchant, "NEW_ACCOUNT_NEEDED", Some(7)).await;

    assert_eq!(
        read(&service, of_the_merchant()).await["newPayoutAccountNeeded"],
        serde_json::json!({ "accountId": "7", "since": "2027-01-05T00:01:00Z" })
    );
}
