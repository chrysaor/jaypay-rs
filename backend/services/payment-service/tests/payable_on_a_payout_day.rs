mod support;

use jaypay_business_zone::BusinessZone;
use jaypay_common::metrics::Gauge;
use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::PgStore,
    },
    application::Payments,
    domain::payout_day::payout_day_of,
};
use reqwest::StatusCode;
use support::Payment;
use time::{Date, Duration, Month, OffsetDateTime};

const MONDAY: (i32, Month, u8) = (2027, Month::January, 18);

fn payout_day() -> Date {
    Date::from_calendar_date(MONDAY.0, MONDAY.1, MONDAY.2).unwrap()
}

fn zone(name: &str) -> BusinessZone {
    BusinessZone::named(name).unwrap()
}

fn midnight_in_tokyo() -> OffsetDateTime {
    payout_day().midnight().assume_utc() - Duration::hours(9)
}

fn store(service: &Payment) -> PgStore {
    PgStore::new(
        service.database.clone(),
        Gauge::default(),
        UnpaidGauges::default(),
        MerchantReconciliationGauges::default(),
    )
}

async fn payable(service: &Payment, zone: &BusinessZone) -> Vec<(String, Vec<i64>)> {
    store(service)
        .payable_on(payout_day(), zone)
        .await
        .unwrap()
        .into_iter()
        .map(|due| {
            (
                due.merchant.as_str().to_owned(),
                due.payments.iter().map(|payment| payment.id).collect(),
            )
        })
        .collect()
}

async fn approved(service: &Payment, merchant: &str, at: OffsetDateTime) -> i64 {
    let payment = service.paid(merchant, 9700).await;
    sqlx::query("UPDATE payment SET approved_at = $2 WHERE payment_id = $1")
        .bind(payment)
        .bind(at)
        .execute(service.database.pool())
        .await
        .unwrap();
    payment
}

async fn change(service: &Payment, sql: &'static str, id: i64) {
    let changed = sqlx::query(sql)
        .bind(id)
        .execute(service.database.pool())
        .await
        .unwrap();
    assert_eq!(changed.rows_affected(), 1, "{sql}");
}

#[tokio::test]
async fn the_payments_approved_before_the_midnight_of_the_payout_day_are_read_by_merchant() {
    let service = Payment::start().await;
    let one = service.merchant().await;
    let other = service.merchant().await;
    let midnight = midnight_in_tokyo();
    let of_friday = approved(&service, &one, midnight - Duration::days(3)).await;
    let of_the_other = approved(&service, &other, midnight - Duration::days(1)).await;
    let last = approved(&service, &one, midnight - Duration::MICROSECOND).await;
    let first_of_the_next = approved(&service, &one, midnight).await;

    let mut expected = vec![
        (one.clone(), vec![of_friday, last]),
        (other.clone(), vec![of_the_other]),
    ];
    expected.sort_by_key(|(merchant, _)| merchant.parse::<i64>().unwrap());
    assert_eq!(payable(&service, &zone("Asia/Tokyo")).await, expected);
    for (at, included) in [(midnight - Duration::MICROSECOND, true), (midnight, false)] {
        assert_eq!(
            payout_day_of(&zone("Asia/Tokyo"), at).unwrap() == payout_day(),
            included,
            "{at}"
        );
    }

    let in_utc = payable(&service, &zone("UTC")).await;
    let of_one = in_utc
        .iter()
        .find(|(merchant, _)| *merchant == one)
        .unwrap();
    assert_eq!(of_one.1, [of_friday, last, first_of_the_next]);
}

#[tokio::test]
async fn a_payment_settlement_would_not_take_is_not_read_for_a_payout_day() {
    let service = Payment::start().await;
    let before = midnight_in_tokyo() - Duration::hours(1);
    let taken_from = service.merchant().await;
    let taken = approved(&service, &taken_from, before).await;

    for sql in [
        "UPDATE payment SET payment_status = 'SETTLED', settled_at = now() WHERE payment_id = $1",
        "UPDATE payment SET settlement_hold = 'ENTRY_NOT_POSTABLE', settlement_held_at = now() \
         WHERE payment_id = $1",
        "UPDATE payment SET refunded_amount = request_price, refunded_fee = fee, refund_count = 1 \
         WHERE payment_id = $1",
        "UPDATE payment SET approved_at = NULL WHERE payment_id = $1",
        "INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
             merchant_share, reason, memo, requester_kind, requester, refund_status, requested_at) \
         SELECT payment_id, franchise_id, 7, 'refund-' || payment_id, 100, 3, 97, 'DUPLICATE', \
             'Paid twice', 'STAFF', 'manager-kim', 'REQUESTED', now() \
         FROM payment WHERE payment_id = $1",
        "INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
             merchant_share, reason, memo, requester_kind, requester, refund_status, requested_at, \
             concluded_at, after_payout) \
         SELECT payment_id, franchise_id, 7, 'refund-' || payment_id, 10000, 299, 9701, 'DUPLICATE', \
             'Paid twice', 'STAFF', 'manager-kim', 'SUCCEEDED', now(), now(), true \
         FROM payment WHERE payment_id = $1",
        "INSERT INTO merchant_reconciliation_mismatch \
             (merchant_id, equation, expected, in_flight, found, first_seen_at, last_checked_at) \
         SELECT franchise_id, 'SALES', 10000, 0, 9700, now(), now() \
         FROM payment WHERE payment_id = $1",
    ] {
        let merchant = service.merchant().await;
        let left = approved(&service, &merchant, before).await;
        change(&service, sql, left).await;
        assert_eq!(
            payable(&service, &zone("Asia/Tokyo")).await,
            [(taken_from.clone(), vec![taken])],
            "{sql}"
        );
    }

    let suspended = service.merchant().await;
    approved(&service, &suspended, before).await;
    let (status, body) = service
        .change_merchant(
            &format!("/merchants/{suspended}"),
            r#"{"feeRateBasisPoints":300,"merchantStatus":"SUSPENDED"}"#,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        payable(&service, &zone("Asia/Tokyo")).await,
        [(taken_from, vec![taken])]
    );
}
