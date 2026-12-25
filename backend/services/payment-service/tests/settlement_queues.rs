mod support;

use reqwest::StatusCode;
use serde_json::Value;
use support::Payment;

const ACCOUNT: (&str, &str) = ("jaybank", "110-234-567890");

async fn listed(service: &Payment, path: &str) -> Value {
    let (status, body) = service.get(path).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}

fn ids(rows: &Value) -> Vec<i64> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| row["paymentId"].as_i64().unwrap())
        .collect()
}

async fn three_paid_payments(service: &Payment) -> Vec<i64> {
    let mut paid = Vec::new();
    for _ in 0..3 {
        let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
        paid.push(service.paid(&merchant, 9700).await);
    }
    paid
}

async fn pages_oldest_first(service: &Payment, list: &str, paid: &[i64]) {
    let all = listed(service, list).await;
    assert_eq!(ids(&all["payments"]), paid, "{all}");
    assert_eq!(all["nextAfter"], Value::Null, "{all}");
    assert_eq!(all["total"], 3, "{all}");

    let first = listed(service, &format!("{list}?size=2")).await;
    assert_eq!(ids(&first["payments"]), paid[..2], "{first}");
    assert_eq!(first["total"], 3, "{first}");
    let mark = first["nextAfter"]
        .as_str()
        .expect("a mark after a full page");
    let rest = listed(service, &format!("{list}?size=2&after={mark}")).await;
    assert_eq!(ids(&rest["payments"]), paid[2..], "{rest}");
    assert_eq!(rest["nextAfter"], Value::Null, "{rest}");
    assert_eq!(rest["total"], 3, "{rest}");

    for wrong in [
        "size=0",
        "size=201",
        "size=x",
        "after=x",
        "after=1.0",
        "before=5",
        "size=2&size=3",
    ] {
        let (status, body) = service.get(&format!("{list}?{wrong}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}: {body}");
        assert_eq!(body["error"], "INVALID_QUEUE_PAGE", "{wrong}: {body}");
    }
}

#[tokio::test]
async fn the_payments_waiting_for_settlement_page_oldest_first_after_a_mark_with_their_total_also_without_a_page_asked()
 {
    let service = Payment::start().await;
    let paid = three_paid_payments(&service).await;

    pages_oldest_first(&service, "/payment/normal-status", &paid).await;
}

#[tokio::test]
async fn the_unpaid_payments_page_oldest_first_after_a_mark_with_their_total_also_without_a_page_asked()
 {
    let service = Payment::start().await;
    let paid = three_paid_payments(&service).await;

    pages_oldest_first(&service, "/settlement/unpaid-payments", &paid).await;
}

#[tokio::test]
async fn the_unpaid_payments_of_one_reason_page_apart_and_every_page_counts_the_payments_of_each_reason()
 {
    let service = Payment::start().await;
    let switched_off = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
    let behind_the_switch = service.paid(&switched_off, 9700).await;
    let paid = three_paid_payments(&service).await;
    let (answered, body) = service
        .change_merchant(
            &format!("/merchants/{switched_off}"),
            r#"{"feeRateBasisPoints":300,"merchantStatus":"SUSPENDED"}"#,
        )
        .await;
    assert_eq!(answered, StatusCode::OK, "{body}");
    let counted = serde_json::json!([
        { "reason": "MERCHANT_SWITCHED_OFF", "payments": 1 },
        { "reason": "NOT_TRIED", "payments": 3 },
    ]);

    let every = listed(&service, "/settlement/unpaid-payments").await;
    assert_eq!(
        ids(&every["payments"]),
        [behind_the_switch, paid[0], paid[1], paid[2]],
        "{every}"
    );
    assert_eq!(every["total"], 4, "{every}");
    assert_eq!(every["byReason"], counted, "{every}");

    let first = listed(
        &service,
        "/settlement/unpaid-payments?size=2&reason=NOT_TRIED",
    )
    .await;
    assert_eq!(ids(&first["payments"]), paid[..2], "{first}");
    assert_eq!(first["total"], 3, "{first}");
    assert_eq!(first["byReason"], counted, "{first}");
    let mark = first["nextAfter"]
        .as_str()
        .expect("a mark after a full page");
    let rest = listed(
        &service,
        &format!("/settlement/unpaid-payments?size=2&reason=NOT_TRIED&after={mark}"),
    )
    .await;
    assert_eq!(ids(&rest["payments"]), paid[2..], "{rest}");
    assert_eq!(rest["nextAfter"], Value::Null, "{rest}");

    let (status, body) = service
        .get("/settlement/unpaid-payments?size=2&reason=WAITING")
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "UNPAID_REASON_UNKNOWN", "{body}");
}

#[tokio::test]
async fn a_request_without_a_page_gets_the_oldest_fifty_payments_and_the_mark_of_the_next_page() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
    let paid: Vec<i64> = sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at) \
         SELECT 'paid-' || number, 1000007, $1, 1000, 300, 30, 970, 'PAID', \
                now() - make_interval(mins => 60 - number), now() \
         FROM generate_series(1, 51) AS number RETURNING payment_id",
    )
    .bind(merchant.parse::<i64>().unwrap())
    .fetch_all(service.database.pool())
    .await
    .unwrap();

    for list in ["/payment/normal-status", "/settlement/unpaid-payments"] {
        let first = listed(&service, list).await;
        assert_eq!(ids(&first["payments"]), paid[..50], "{list}");
        assert_eq!(first["total"], 51, "{list}");
        let mark = first["nextAfter"].as_str().unwrap();
        let rest = listed(&service, &format!("{list}?after={mark}")).await;
        assert_eq!(ids(&rest["payments"]), paid[50..], "{list}");
        assert_eq!(rest["nextAfter"], Value::Null, "{list}");
    }
}
