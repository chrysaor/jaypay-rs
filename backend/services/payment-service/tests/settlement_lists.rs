mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::Payment;

const ACCOUNT: (&str, &str) = ("jaybank", "110-234-567890");

async fn execute(service: &Payment, sql: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(service.database.pool())
        .await
        .unwrap();
}

async fn listed(service: &Payment, path: &str) -> Value {
    let (status, body) = service.get(path).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}

fn ids(rows: &Value, field: &str) -> Vec<i64> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| row[field].as_i64().unwrap())
        .collect()
}

async fn three_unconfirmed_payouts_and_three_succeeded_refunds(service: &Payment) {
    service
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(ACCOUNT.1.to_owned()));
    let mut paid = Vec::new();
    for _ in 0..3 {
        let merchant = service.merchant_with_account(ACCOUNT.0, ACCOUNT.1).await;
        let payment = service.paid(&merchant, 9700).await;
        paid.push((merchant, payment));
    }
    service.settle().await;
    for (merchant, payment) in paid {
        execute(
            service,
            &format!(
                "INSERT INTO refund \
                     (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, merchant_share, reason, \
                      memo, requester_kind, requester, refund_status, requested_at, concluded_at, after_payout) \
                     VALUES ({payment}, {merchant}, 1000007, 'refund-{payment}', 2000, 60, 1940, 'DUPLICATE', \
                             'Paid twice', 'STAFF', 'manager-kim', 'SUCCEEDED', now(), now(), true);"
            ),
        )
        .await;
    }
}

fn mark_of(rows_under: &str, id: i64) -> Value {
    if rows_under == "payouts" {
        json!(id.to_string())
    } else {
        json!(id)
    }
}

async fn pages_newest_first(service: &Payment, list: &str, rows_under: &str, id: &str) {
    let all = listed(service, list).await;
    let every = ids(&all[rows_under], id);
    assert_eq!(every.len(), 3, "{all}");
    assert!(every.is_sorted_by(|newer, older| newer > older), "{all}");
    assert_eq!(all["nextBefore"], Value::Null, "{all}");

    let first = listed(service, &format!("{list}&size=2")).await;
    assert_eq!(ids(&first[rows_under], id), every[..2]);
    assert_eq!(first["nextBefore"], mark_of(rows_under, every[1]));
    let rest = listed(service, &format!("{list}&size=2&before={}", every[1])).await;
    assert_eq!(ids(&rest[rows_under], id), every[2..]);
    assert_eq!(rest["nextBefore"], Value::Null);

    for wrong in [
        "size=0",
        "size=201",
        "before=0",
        "before=x",
        "size=2&size=3",
    ] {
        let (status, body) = service.get(&format!("{list}&{wrong}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}: {body}");
        assert_eq!(body["error"], "INVALID_PAGE", "{wrong}: {body}");
    }
}

#[tokio::test]
async fn the_payouts_of_a_status_page_newest_first_from_a_cursor_also_without_a_page_asked() {
    let service = Payment::start().await;
    three_unconfirmed_payouts_and_three_succeeded_refunds(&service).await;

    pages_newest_first(
        &service,
        "/settlement/payouts?status=UNCONFIRMED",
        "payouts",
        "payoutId",
    )
    .await;
}

#[tokio::test]
async fn the_refunds_of_a_status_page_newest_first_from_a_cursor_also_without_a_page_asked() {
    let service = Payment::start().await;
    three_unconfirmed_payouts_and_three_succeeded_refunds(&service).await;

    pages_newest_first(
        &service,
        "/settlement/refunds?status=SUCCEEDED",
        "refunds",
        "refundId",
    )
    .await;
}

async fn pages_newest_first_by(service: &Payment, list: &str, rows_under: &str, id: &str) {
    let all = listed(service, list).await;
    let every = ids(&all[rows_under], id);
    assert_eq!(every.len(), 3, "{all}");
    assert!(every.is_sorted_by(|newer, older| newer > older), "{all}");
    assert_eq!(all["nextBefore"], Value::Null, "{all}");
    let first = listed(service, &format!("{list}?size=2")).await;
    assert_eq!(ids(&first[rows_under], id), every[..2]);
    assert_eq!(first["nextBefore"], mark_of(rows_under, every[1]));
    let rest = listed(service, &format!("{list}?size=2&before={}", every[1])).await;
    assert_eq!(ids(&rest[rows_under], id), every[2..]);
    assert_eq!(rest["nextBefore"], Value::Null);
    for wrong in ["size=0", "size=201", "before=0", "before=x"] {
        let (status, body) = service.get(&format!("{list}?{wrong}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}: {body}");
        assert_eq!(body["error"], "INVALID_PAGE", "{wrong}: {body}");
    }
}

#[tokio::test]
async fn the_keys_of_a_merchant_page_newest_first_also_without_a_page_asked() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    for _ in 0..3 {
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
    }
    let list = format!("/merchants/{merchant}/api-keys");

    pages_newest_first_by(&service, &list, "keys", "keyId").await;
}

#[tokio::test]
async fn the_payout_stops_of_merchants_are_the_open_blocks_of_one_merchant_and_page_newest_first() {
    let service = Payment::start().await;
    for merchant in [Some("30"), Some("10"), None, Some("20")] {
        let (status, answer) = service
            .send(
                service
                    .client()
                    .post(format!("{}/settlement/payout-stop", service.service))
                    .header("x-jaypay-staff", "manager-kim")
                    .json(&service.naming_the_stop(json!({
                        "merchantId": merchant,
                        "reasonCode": "OTHER",
                        "reason": "Asked by the bank",
                    }))),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    let list = "/settlement/payout-stop/merchants";
    pages_newest_first_by(&service, list, "stops", "blockId").await;
    let bare = listed(&service, list).await;
    let mut merchants: Vec<&str> = bare["stops"]
        .as_array()
        .unwrap()
        .iter()
        .map(|stop| {
            assert_eq!(stop.get("authority"), None, "{stop}");
            assert_eq!(stop["stopId"], Value::Null, "{stop}");
            assert!(stop["blockId"].is_i64(), "{stop}");
            stop["merchantId"].as_str().unwrap()
        })
        .collect();
    merchants.sort_unstable();
    assert_eq!(merchants, ["10", "20", "30"], "{bare}");
}

#[tokio::test]
async fn a_request_without_a_page_gets_the_newest_fifty_of_a_settlement_list_and_the_cursor_of_the_next_page()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    execute(
        &service,
        &format!(
            "INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, \
                 payout_status, requested_at, answered_at) \
             SELECT 'settlement-' || number, {merchant}, 970, 'jaybank', '100-1', 'PAID', now(), now() \
             FROM generate_series(1, 51) AS number; \
             WITH paid AS (INSERT INTO payment (request_id, request_membership_id, franchise_id, \
                 request_price, fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at) \
                 SELECT 'paid-' || number, 1000007, {merchant}, 1000, 300, 30, 970, 'PAID', now(), now() \
                 FROM generate_series(1, 51) AS number RETURNING payment_id) \
             INSERT INTO payout_payment (payout_id, payment_id, attempt) \
             SELECT payout.payout_id, paid.payment_id, 1 \
             FROM (SELECT payout_id, row_number() OVER (ORDER BY payout_id) AS place FROM payout) payout \
             JOIN (SELECT payment_id, row_number() OVER (ORDER BY payment_id) AS place FROM paid) paid USING (place); \
             INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
                 merchant_share, reason, requester_kind, requester, refund_status, requested_at, concluded_at) \
             SELECT payment_id, franchise_id, request_membership_id, 'refund-' || payment_id, 100, 3, 97, \
                 'DUPLICATE', 'STAFF', 'manager-kim', 'SUCCEEDED', now(), now() FROM payment"
        ),
    )
    .await;

    for (list, rows_under, id) in [
        ("/settlement/payouts?status=PAID", "payouts", "payoutId"),
        (
            "/settlement/refunds?status=SUCCEEDED",
            "refunds",
            "refundId",
        ),
    ] {
        let first = listed(&service, list).await;
        let newest = ids(&first[rows_under], id);
        assert_eq!(newest.len(), 50, "{list}");
        assert_eq!(
            first["nextBefore"],
            mark_of(rows_under, newest[49]),
            "{list}"
        );
        let rest = listed(&service, &format!("{list}&before={}", newest[49])).await;
        assert_eq!(ids(&rest[rows_under], id).len(), 1, "{list}");
        assert_eq!(rest["nextBefore"], Value::Null, "{list}");
    }
}
