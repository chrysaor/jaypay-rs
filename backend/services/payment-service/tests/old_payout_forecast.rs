mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::Payment;

const FORECAST: &str = "/payment/old-payouts/forecast";
const SENT: i64 = 970;

async fn read(service: &Payment, query: &str) -> (StatusCode, Value) {
    service
        .send(
            service.by_staff(
                service
                    .client()
                    .get(format!("{}{FORECAST}{query}", service.service)),
            ),
        )
        .await
}

async fn approved_days_ago(
    service: &Payment,
    merchant: &str,
    days: i32,
    payments: i32,
    status: &str,
) {
    sqlx::query(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
           fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at) \
         SELECT gen_random_uuid()::text, 7, $1, $2 + 300, 300, 300, $2, $5, \
                now() - make_interval(days => $3), now() - make_interval(days => $3) \
         FROM generate_series(1, $4)",
    )
    .bind(merchant.parse::<i64>().unwrap())
    .bind(SENT)
    .bind(days)
    .bind(payments)
    .bind(status)
    .execute(service.database.pool())
    .await
    .unwrap();
}

fn of(payments: i64) -> Value {
    json!({ "payments": payments, "amount": payments * SENT })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_forecast_adds_the_busiest_day_of_a_merchant_for_each_day_of_the_stop_to_what_waits() {
    let service = Payment::start().await;
    let small = service.merchant().await;
    let large = service.merchant().await;
    approved_days_ago(&service, &small, 0, 2, "PAID").await;
    approved_days_ago(&service, &small, 3, 1, "PAID").await;
    approved_days_ago(&service, &small, 3, 4, "SETTLED").await;
    approved_days_ago(&service, &small, 40, 1, "PAID").await;
    approved_days_ago(&service, &small, 40, 30, "SETTLED").await;
    approved_days_ago(&service, &large, 1, 2001, "PAID").await;

    let (status, forecast) = read(&service, "?days=5").await;

    assert_eq!(status, StatusCode::OK, "{forecast}");
    assert_eq!(forecast["days"], 5, "{forecast}");
    assert_eq!(forecast["mostPaymentsOfABatch"], 10_000, "{forecast}");
    assert_eq!(
        forecast["counts"],
        json!({ "merchants": 2, "overABatch": 1 })
    );
    assert_eq!(forecast["nextAfter"], Value::Null);
    let merchants = forecast["merchants"].as_array().unwrap();
    let mut expected = [
        json!({
            "merchantId": small, "waiting": of(4), "busiestDay": of(5), "forecast": of(4 + 5 * 5),
            "overABatch": false,
        }),
        json!({
            "merchantId": large, "waiting": of(2001), "busiestDay": of(2001),
            "forecast": of(2001 + 5 * 2001), "overABatch": true,
        }),
    ];
    expected.sort_by_key(|merchant| {
        merchant["merchantId"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .unwrap()
    });
    assert_eq!(merchants, &expected, "{forecast}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_pages_of_the_forecast_follow_the_numbers_of_the_merchants() {
    let service = Payment::start().await;
    let first = service.merchant().await;
    let second = service.merchant().await;
    approved_days_ago(&service, &first, 0, 1, "PAID").await;
    approved_days_ago(&service, &second, 0, 1, "PAID").await;
    let (first, second) = if first.parse::<i64>().unwrap() < second.parse::<i64>().unwrap() {
        (first, second)
    } else {
        (second, first)
    };

    let (status, page) = read(&service, "?days=1&size=1").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["merchants"][0]["merchantId"], first, "{page}");
    assert_eq!(page["nextAfter"], first, "{page}");
    let (_, next) = read(&service, &format!("?days=1&size=1&after={first}")).await;
    assert_eq!(next["merchants"][0]["merchantId"], second, "{next}");
    assert_eq!(next["nextAfter"], Value::Null, "{next}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_staff_read_the_forecast_and_only_for_1_to_31_days() {
    let service = Payment::start().await;

    let (status, refused) = service
        .send(
            service
                .client()
                .get(format!("{}{FORECAST}?days=5", service.service)),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "OLD_PAYOUT_FORECAST_ONLY_FOR_STAFF");
    for query in ["", "?days=0", "?days=32", "?days=five", "?days=1&days=2"] {
        let (status, refused) = read(&service, query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query} {refused}");
        assert_eq!(refused["error"], "INVALID_FORECAST_DAYS", "{query}");
    }
}
