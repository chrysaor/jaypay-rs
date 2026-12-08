mod support;

use jaypay_common::instant;
use reqwest::{Method, RequestBuilder, StatusCode};
use serde_json::{Value, json};
use support::{Payment, error, payment, request_id};
use time::OffsetDateTime;
use uuid::Uuid;

const SITE: &str = "x-jaypay-customer-site";
const MEMBER: &str = "x-jaypay-member-id";
const FIGURES: [&str; 12] = [
    "count",
    "sales",
    "refunds",
    "fees",
    "paidOut",
    "notPaidOut",
    "receivable",
    "payments",
    "failed",
    "waitingForPayout",
    "timedPayouts",
    "secondsToPayout",
];

fn at(text: &str) -> OffsetDateTime {
    instant::parse(text).unwrap()
}

fn as_member(request: RequestBuilder, member: &str) -> RequestBuilder {
    request.header(SITE, "true").header(MEMBER, member)
}

fn get(service: &Payment, path: &str) -> RequestBuilder {
    service.client().get(format!("{}{path}", service.service))
}

async fn read(service: &Payment, request: RequestBuilder) -> Value {
    let (status, body) = service.send(request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn insert_at(
    service: &Payment,
    merchant: &str,
    status: &str,
    price: i64,
    at: OffsetDateTime,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at, settled_at) \
         VALUES ($1, 7, $2, $3, 300, $3 * 3 / 100, $3 - $3 * 3 / 100, $4, $5, \
                 CASE WHEN $4 IN ('PAID', 'SETTLED') THEN $5 + interval '1 second' END, \
                 CASE WHEN $4 = 'SETTLED' THEN $5 + interval '1 hour 1 second' END) \
         RETURNING payment_id",
    )
    .bind(request_id())
    .bind(merchant.parse::<i64>().unwrap())
    .bind(price)
    .bind(status)
    .bind(at)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

async fn refunded(service: &Payment, payment_id: i64, amount: i64, at: OffsetDateTime) {
    sqlx::query(
        "WITH refunded AS (UPDATE payment SET refunded_amount = refunded_amount + $2, \
                refunded_fee = refunded_fee + $2 * 3 / 100 \
            WHERE payment_id = $1 RETURNING payment_id, franchise_id, request_membership_id) \
         INSERT INTO refund (payment_id, merchant_id, payer_id, amount, fee_back, merchant_share, \
             reason, idempotency_key, requester_kind, requester, refund_status, requested_at, concluded_at) \
         SELECT payment_id, franchise_id, request_membership_id, $2, $2 * 3 / 100, $2 - $2 * 3 / 100, \
             'DUPLICATE', $3, 'STAFF', 'operator-lee', 'SUCCEEDED', $4, $4 FROM refunded",
    )
    .bind(payment_id)
    .bind(amount)
    .bind(Uuid::new_v4().to_string())
    .bind(at)
    .execute(service.database.pool())
    .await
    .unwrap();
}

fn period(from: OffsetDateTime, to: OffsetDateTime) -> [(&'static str, String); 2] {
    [("from", instant::text(from)), ("to", instant::text(to))]
}

async fn statistics(
    service: &Payment,
    merchant: &str,
    from: OffsetDateTime,
    to: OffsetDateTime,
    unit: &str,
    zone: &str,
) -> Value {
    read(
        service,
        get(service, &format!("/merchants/{merchant}/statistics"))
            .query(&period(from, to))
            .query(&[("unit", unit), ("timeZone", zone)]),
    )
    .await
}

async fn summary(
    service: &Payment,
    merchant: &str,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Value {
    read(
        service,
        get(service, &format!("/merchants/{merchant}/payments/summary")).query(&period(from, to)),
    )
    .await
}

async fn statement(
    service: &Payment,
    merchant: &str,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Value {
    read(
        service,
        get(service, &format!("/merchants/{merchant}/statement")).query(&period(from, to)),
    )
    .await
}

fn starts(statistics: &Value) -> Vec<&str> {
    statistics["buckets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|bucket| bucket["start"].as_str().unwrap())
        .collect()
}

fn total(statistics: &Value, figure: &str) -> i64 {
    statistics["buckets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|bucket| bucket[figure].as_i64().unwrap())
        .sum()
}

#[tokio::test]
async fn the_buckets_of_the_statistics_add_up_to_the_summary_and_the_statement_of_the_period() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();
    let other = service.jaypay.merchant();
    let from = at("2026-11-01T00:00:00Z");
    let to = at("2026-11-08T00:00:00Z");
    let settled = insert_at(
        &service,
        &merchant,
        "SETTLED",
        10_000,
        at("2026-11-01T09:00:00Z"),
    )
    .await;
    insert_at(
        &service,
        &merchant,
        "SETTLED",
        20_000,
        at("2026-11-01T23:59:00Z"),
    )
    .await;
    let paid = insert_at(
        &service,
        &merchant,
        "PAID",
        7_000,
        at("2026-11-03T12:00:00Z"),
    )
    .await;
    insert_at(
        &service,
        &merchant,
        "FAILED",
        3_000,
        at("2026-11-03T13:00:00Z"),
    )
    .await;
    insert_at(
        &service,
        &merchant,
        "REQUESTED",
        4_000,
        at("2026-11-07T23:00:00Z"),
    )
    .await;
    insert_at(
        &service,
        &merchant,
        "PAID",
        9_000,
        at("2026-10-31T23:59:00Z"),
    )
    .await;
    insert_at(
        &service,
        &merchant,
        "PAID",
        9_000,
        at("2026-11-08T00:00:00Z"),
    )
    .await;
    insert_at(&service, &other, "PAID", 50_000, at("2026-11-02T00:00:00Z")).await;
    refunded(&service, settled, 1_000, at("2026-11-02T10:00:00Z")).await;
    refunded(&service, paid, 2_000, at("2026-11-04T10:00:00Z")).await;

    let days = statistics(&service, &merchant, from, to, "DAY", "UTC").await;
    let summary = summary(&service, &merchant, from, to).await;
    let statement = statement(&service, &merchant, from, to).await;

    assert_eq!(
        starts(&days),
        [
            "2026-11-01T00:00:00Z",
            "2026-11-03T00:00:00Z",
            "2026-11-07T00:00:00Z"
        ],
        "{days}"
    );
    for figure in FIGURES {
        assert_eq!(
            total(&days, figure),
            summary[figure].as_i64().unwrap(),
            "{figure} {days} {summary}"
        );
        assert_eq!(days["total"][figure], summary[figure], "{figure}");
    }
    assert_eq!(
        (
            summary["count"].as_i64(),
            summary["payments"].as_i64(),
            summary["failed"].as_i64()
        ),
        (Some(3), Some(5), Some(1))
    );
    assert_eq!(
        (
            summary["waitingForPayout"].as_i64(),
            summary["timedPayouts"].as_i64(),
            summary["secondsToPayout"].as_i64()
        ),
        (Some(1), Some(2), Some(7200))
    );
    assert_eq!(total(&days, "sales"), statement["sales"].as_i64().unwrap());
    assert_eq!(
        total(&days, "grossFees"),
        statement["fees"].as_i64().unwrap()
    );
    let sale_lines = statement["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|line| line["kind"] == "SALE")
        .count();
    assert_eq!(total(&days, "count"), i64::try_from(sale_lines).unwrap());
    let lines = statement["lines"].as_array().unwrap();
    let net: i64 = lines.iter().map(|line| line["net"].as_i64().unwrap()).sum();
    assert_eq!(net, statement["net"].as_i64().unwrap());
    assert_eq!(days["unit"], "DAY");
    assert_eq!(days["timeZone"], "UTC");
}

#[tokio::test]
async fn a_bucket_starts_at_midnight_of_the_time_zone_the_merchant_asks_for() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();
    let from = at("2026-02-28T15:00:00Z");
    let to = at("2026-04-30T15:00:00Z");
    insert_at(
        &service,
        &merchant,
        "PAID",
        10_000,
        at("2026-03-31T16:30:00Z"),
    )
    .await;
    insert_at(
        &service,
        &merchant,
        "PAID",
        20_000,
        at("2026-03-31T14:30:00Z"),
    )
    .await;

    let seoul = statistics(&service, &merchant, from, to, "MONTH", "Asia/Seoul").await;
    let utc = statistics(&service, &merchant, from, to, "MONTH", "UTC").await;
    let weeks = statistics(&service, &merchant, from, to, "WEEK", "Asia/Seoul").await;

    assert_eq!(
        starts(&seoul),
        ["2026-02-28T15:00:00Z", "2026-03-31T15:00:00Z"],
        "{seoul}"
    );
    assert_eq!(starts(&utc), ["2026-03-01T00:00:00Z"], "{utc}");
    assert_eq!(starts(&weeks), ["2026-03-29T15:00:00Z"], "{weeks}");
    assert_eq!(total(&seoul, "sales"), 30_000);
}

async fn statistics_refusal(
    service: &Payment,
    merchant: &str,
    query: Vec<(&'static str, String)>,
) -> (StatusCode, String) {
    let (status, body) = service
        .send(get(service, &format!("/merchants/{merchant}/statistics")).query(&query))
        .await;
    (status, error(&body).to_owned())
}

#[tokio::test]
async fn statistics_need_a_known_unit_a_known_time_zone_and_a_period_of_at_most_a_year() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();
    let from = at("2026-01-01T00:00:00Z");
    let asked = |to: OffsetDateTime, unit: &str, zone: &str| {
        let mut query = period(from, to).to_vec();
        query.push(("unit", unit.to_owned()));
        query.push(("timeZone", zone.to_owned()));
        query
    };

    assert_eq!(
        statistics_refusal(
            &service,
            &merchant,
            asked(from + time::Duration::days(7), "HOUR", "UTC")
        )
        .await,
        (
            StatusCode::BAD_REQUEST,
            "STATISTICS_UNIT_UNKNOWN".to_owned()
        )
    );
    assert_eq!(
        statistics_refusal(
            &service,
            &merchant,
            asked(from + time::Duration::days(7), "DAY", "Mars/Olympus")
        )
        .await,
        (StatusCode::BAD_REQUEST, "TIME_ZONE_UNKNOWN".to_owned())
    );
    assert_eq!(
        statistics_refusal(
            &service,
            &merchant,
            asked(from + time::Duration::days(7), "DAY", "UTC'; SELECT 1 --")
        )
        .await,
        (StatusCode::BAD_REQUEST, "TIME_ZONE_UNKNOWN".to_owned())
    );
    assert_eq!(
        statistics_refusal(&service, &merchant, vec![("unit", "DAY".to_owned())]).await,
        (
            StatusCode::BAD_REQUEST,
            "STATISTICS_PERIOD_REQUIRED".to_owned()
        )
    );
    assert_eq!(
        statistics_refusal(
            &service,
            &merchant,
            asked(from + time::Duration::days(367), "MONTH", "UTC")
        )
        .await,
        (
            StatusCode::BAD_REQUEST,
            "STATISTICS_PERIOD_TOO_LONG".to_owned()
        )
    );
    let (status, _) = service
        .send(
            get(&service, &format!("/merchants/{merchant}/statistics"))
                .query(&period(from, from + time::Duration::days(366))),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}

fn console_routes(merchant: &str, payment_id: i64) -> Vec<(Method, String)> {
    [
        (Method::GET, format!("/merchants/{merchant}")),
        (Method::GET, format!("/merchants/{merchant}/payments")),
        (
            Method::GET,
            format!("/merchants/{merchant}/payments/summary"),
        ),
        (Method::GET, format!("/merchants/{merchant}/statistics")),
        (Method::GET, format!("/merchants/{merchant}/payouts")),
        (Method::GET, format!("/merchants/{merchant}/reconciliation")),
        (Method::GET, format!("/merchants/{merchant}/statement")),
        (Method::GET, format!("/merchants/{merchant}/refunds")),
        (
            Method::GET,
            format!("/merchants/{merchant}/refund-controls"),
        ),
        (
            Method::GET,
            format!("/merchants/{merchant}/webhook-endpoints"),
        ),
        (
            Method::POST,
            format!("/merchants/{merchant}/webhook-endpoints"),
        ),
        (
            Method::POST,
            format!("/merchants/{merchant}/webhook-endpoints/1/disable"),
        ),
        (
            Method::POST,
            format!("/merchants/{merchant}/webhook-endpoints/1/rotate-signing-secret"),
        ),
        (
            Method::GET,
            format!("/merchants/{merchant}/webhook-endpoints/1/changes"),
        ),
        (
            Method::GET,
            format!("/merchants/{merchant}/webhook-deliveries"),
        ),
        (
            Method::POST,
            format!("/merchants/{merchant}/webhook-deliveries/1/resend"),
        ),
        (Method::GET, format!("/merchants/{merchant}/api-keys")),
        (Method::POST, format!("/merchants/{merchant}/api-keys")),
        (Method::DELETE, format!("/merchants/{merchant}/api-keys/1")),
        (
            Method::GET,
            format!("/merchants/{merchant}/api-key-changes"),
        ),
        (Method::GET, format!("/payments/{payment_id}/refunds")),
        (Method::POST, format!("/payments/{payment_id}/refunds")),
    ]
    .into_iter()
    .collect()
}

#[tokio::test]
async fn a_merchant_on_the_customer_site_is_refused_every_route_of_another_merchant() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();
    let signed_in = service.jaypay.merchant();
    let payment_id = insert_at(
        &service,
        &merchant,
        "PAID",
        10_000,
        OffsetDateTime::now_utc(),
    )
    .await;

    for (method, path) in console_routes(&merchant, payment_id) {
        let request = as_member(
            service
                .client()
                .request(method.clone(), format!("{}{path}", service.service))
                .header("content-type", "application/json")
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .body(
                    json!({"url": "https://shop.example/hooks", "reasonCode": "OTHER", "reason": "DUPLICATE", "amount": 1000})
                        .to_string(),
                ),
            &signed_in,
        );
        let (status, body) = service.send(request).await;
        let expected = if path.starts_with("/payments/") {
            (StatusCode::NOT_FOUND, "PAYMENT_NOT_FOUND")
        } else {
            (StatusCode::FORBIDDEN, "NOT_YOUR_MEMBERSHIP")
        };
        assert_eq!((status, error(&body)), expected, "{method} {path} {body}");
    }
}

#[tokio::test]
async fn a_merchant_asks_a_refund_of_its_payment_on_the_customer_site_and_sees_it_in_its_list() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(100_000);
    let merchant = service.jaypay.merchant_with_account("KB", "100-285");
    let paid = service
        .pay(&payment(&request_id(), &payer, &merchant, "10000"))
        .await;
    let payment_id = paid["paymentId"].as_i64().unwrap();

    let (status, refund) = service
        .send(as_member(
            service
                .client()
                .post(format!("{}/payments/{payment_id}/refunds", service.service))
                .header("content-type", "application/json")
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .body(json!({"amount": 4000, "reason": "REQUESTED_BY_CUSTOMER", "memo": "one cup was cold"}).to_string()),
            &merchant,
        ))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(refund["requesterKind"], "MEMBER", "{refund}");
    assert_eq!(
        refund["requester"],
        format!("member:{merchant}"),
        "{refund}"
    );

    let listed = read(
        &service,
        as_member(
            get(&service, &format!("/merchants/{merchant}/refunds")),
            &merchant,
        ),
    )
    .await;
    assert_eq!(
        listed["refunds"][0]["refundId"], refund["refundId"],
        "{listed}"
    );
    let of_payment = read(
        &service,
        as_member(
            get(&service, &format!("/payments/{payment_id}/refunds")),
            &merchant,
        ),
    )
    .await;
    assert_eq!(
        of_payment["refunds"][0]["refundId"], refund["refundId"],
        "{of_payment}"
    );
}
