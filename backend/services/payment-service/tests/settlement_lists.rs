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
        let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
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

async fn pages_newest_first(service: &Payment, list: &str, rows_under: &str, id: &str) {
    let all = listed(service, &format!("{list}&size=50")).await;
    let every = ids(&all[rows_under], id);
    assert_eq!(every.len(), 3, "{all}");
    assert!(every.is_sorted_by(|newer, older| newer > older), "{all}");
    assert_eq!(all["nextBefore"], Value::Null, "{all}");

    let first = listed(service, &format!("{list}&size=2")).await;
    assert_eq!(ids(&first[rows_under], id), every[..2]);
    assert_eq!(first["nextBefore"], every[1]);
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
async fn the_payouts_of_a_status_page_newest_first_from_a_cursor() {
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
async fn the_payouts_of_a_status_asked_without_a_page_are_the_list_the_site_before_paging_reads() {
    let service = Payment::start().await;
    three_unconfirmed_payouts_and_three_succeeded_refunds(&service).await;

    let paged = listed(&service, "/settlement/payouts?status=UNCONFIRMED&size=50").await;
    let bare = listed(&service, "/settlement/payouts?status=UNCONFIRMED").await;
    assert_eq!(
        ids(&bare, "payoutId"),
        ids(&paged["payouts"], "payoutId"),
        "{bare}"
    );
}

#[tokio::test]
async fn the_refunds_of_a_status_asked_without_a_page_are_the_oldest_first_the_site_before_paging_reads()
 {
    let service = Payment::start().await;
    three_unconfirmed_payouts_and_three_succeeded_refunds(&service).await;

    let paged = listed(&service, "/settlement/refunds?status=SUCCEEDED&size=50").await;
    let mut newest_first = ids(&paged["refunds"], "refundId");
    newest_first.reverse();
    let bare = listed(&service, "/settlement/refunds?status=SUCCEEDED").await;
    assert_eq!(ids(&bare["refunds"], "refundId"), newest_first, "{bare}");
    assert_eq!(bare["nextBefore"], Value::Null, "{bare}");
}

#[tokio::test]
async fn the_refunds_of_a_status_page_newest_first_from_a_cursor() {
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
    let all = listed(service, &format!("{list}?size=50")).await;
    let every = ids(&all[rows_under], id);
    assert_eq!(every.len(), 3, "{all}");
    assert!(every.is_sorted_by(|newer, older| newer > older), "{all}");
    assert_eq!(all["nextBefore"], Value::Null, "{all}");
    let first = listed(service, &format!("{list}?size=2")).await;
    assert_eq!(ids(&first[rows_under], id), every[..2]);
    assert_eq!(first["nextBefore"], every[1]);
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
async fn the_keys_of_a_merchant_page_newest_first_and_without_a_page_are_the_list_before_paging() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();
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
    let before_paging = listed(&service, &list).await;
    let oldest_first = ids(&before_paging, "keyId");
    assert_eq!(oldest_first.len(), 3, "{before_paging}");
    assert!(oldest_first.is_sorted(), "{before_paging}");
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
    let mut every = ids(&bare, "blockId");
    every.sort_unstable_by(|one, other| other.cmp(one));
    let paged = listed(&service, &format!("{list}?size=50")).await;
    assert_eq!(ids(&paged["stops"], "blockId"), every);
    let mut merchants: Vec<&str> = bare
        .as_array()
        .unwrap()
        .iter()
        .map(|stop| {
            assert_eq!(stop["authority"], "MONEY", "{stop}");
            assert_eq!(stop["stopId"], Value::Null, "{stop}");
            assert!(stop["blockId"].is_i64(), "{stop}");
            stop["merchantId"].as_str().unwrap()
        })
        .collect();
    merchants.sort_unstable();
    assert_eq!(merchants, ["10", "20", "30"], "{bare}");
}
