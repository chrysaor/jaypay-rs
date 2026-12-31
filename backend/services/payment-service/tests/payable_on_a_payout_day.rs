mod support;

use jaypay_business_zone::BusinessZone;
use jaypay_common::metrics::Gauge;
use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::PgStore,
    },
    application::PayoutBatches,
    domain::{
        MembershipId,
        payout_batch::{BatchOutcome, PageSettled, PayoutBatch, QuotedForBatch},
        payout_day::payout_day_of,
    },
};
use reqwest::StatusCode;
use support::Payment;
use time::{Date, Duration, Month, OffsetDateTime};
use uuid::Uuid;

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
        BusinessZone::named("Asia/Tokyo").unwrap(),
    )
}

async fn payable(service: &Payment, zone: &BusinessZone) -> Vec<(String, i64)> {
    let store = store(service);
    let due = store.merchants_due(payout_day(), zone).await.unwrap();
    for of in &due {
        assert_eq!(
            store
                .due_of(&of.merchant, payout_day(), zone)
                .await
                .unwrap()
                .as_ref(),
            Some(of)
        );
        assert_eq!(of.amount(), 9700 * of.new_payments);
        assert!(!of.open_batch);
    }
    due.into_iter()
        .map(|of| (of.merchant.as_str().to_owned(), of.new_payments))
        .collect()
}

async fn quoted(service: &Payment, merchant: &str) -> Vec<i64> {
    let merchant = MembershipId::parse(merchant).unwrap();
    let mut quoted = Vec::new();
    loop {
        match store(service)
            .quote_for_a_batch(&merchant, payout_day(), &zone("Asia/Tokyo"), 1)
            .await
            .unwrap()
        {
            QuotedForBatch::Payouts(payouts) => {
                assert_eq!(payouts.len(), 1);
                quoted.extend(payouts.iter().map(|payment| payment.id));
            }
            QuotedForBatch::NothingLeft => return quoted,
            other => panic!("{other:?}"),
        }
    }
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
    approved(&service, &other, midnight - Duration::days(1)).await;
    let last = approved(&service, &one, midnight - Duration::MICROSECOND).await;
    approved(&service, &one, midnight).await;

    let mut expected = vec![(one.clone(), 2), (other.clone(), 1)];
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
    assert_eq!(of_one.1, 3);
    assert_eq!(quoted(&service, &one).await, [of_friday, last]);
}

#[tokio::test]
async fn a_payment_settlement_would_not_take_is_not_read_for_a_payout_day() {
    let service = Payment::start().await;
    let before = midnight_in_tokyo() - Duration::hours(1);
    let taken_from = service.merchant().await;
    approved(&service, &taken_from, before).await;

    for sql in [
        "UPDATE payment SET payment_status = 'SETTLED', settled_at = now() WHERE payment_id = $1",
        "UPDATE payment SET settlement_hold = 'ENTRY_NOT_POSTABLE', settlement_held_at = now() \
         WHERE payment_id = $1",
        "UPDATE payment SET refunded_amount = request_price, refunded_fee = fee, refund_count = 1 \
         WHERE payment_id = $1",
        "UPDATE payment SET approved_at = NULL WHERE payment_id = $1",
        "UPDATE payment SET payout_started_at = now(), payout_owed = payout, payout_offset = 0, \
             payout_quote = 1 WHERE payment_id = $1",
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
            [(taken_from.clone(), 1)],
            "{sql}"
        );
        assert!(quoted(&service, &merchant).await.is_empty(), "{sql}");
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
        [(taken_from.clone(), 1)]
    );
}

#[tokio::test]
async fn nothing_is_quoted_for_a_merchant_while_another_run_or_a_settlement_quotes_it() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = approved(
        &service,
        &merchant,
        midnight_in_tokyo() - Duration::hours(1),
    )
    .await;
    let mut another = service.database.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('merchant-payouts:' || $1, 0))")
        .bind(merchant.parse::<i64>().unwrap())
        .execute(&mut *another)
        .await
        .unwrap();
    let asked = store(&service)
        .quote_for_a_batch(
            &MembershipId::parse(&merchant).unwrap(),
            payout_day(),
            &zone("Asia/Tokyo"),
            100,
        )
        .await
        .unwrap();
    assert!(
        matches!(asked, QuotedForBatch::AnotherRunQuotes),
        "{asked:?}"
    );
    another.rollback().await.unwrap();
    assert_eq!(quoted(&service, &merchant).await, [payment]);
}

async fn a_batch_of_two(service: &Payment) -> (PayoutBatch, Vec<i64>) {
    let merchant = service.merchant().await;
    let before = midnight_in_tokyo() - Duration::hours(1);
    approved(service, &merchant, before).await;
    approved(service, &merchant, before).await;
    let payments = quoted(service, &merchant).await;
    let batch = PayoutBatch {
        batch_id: Uuid::now_v7(),
        merchant: MembershipId::parse(&merchant).unwrap(),
        payout_day: payout_day(),
        amount: 2 * 9700,
        payments: 2,
        made_at: midnight_in_tokyo(),
    };
    store(service).keep_batch(&batch).await.unwrap();
    (batch, payments)
}

#[tokio::test]
async fn a_page_two_instances_read_is_linked_and_counted_once() {
    let service = Payment::start().await;
    let (batch, payments) = a_batch_of_two(&service).await;
    let store = store(&service);
    for linked in [2, 0] {
        let page = store.link_payments(&batch, &payments).await.unwrap();
        assert_eq!(page.unwrap().len(), linked);
    }
    assert!(store.linked_whole(&batch).await.unwrap());
}

#[tokio::test]
async fn an_instance_that_read_the_ledger_before_a_return_was_kept_settles_nothing_after_it() {
    let service = Payment::start().await;
    let (batch, payments) = a_batch_of_two(&service).await;
    let store = store(&service);
    store.link_payments(&batch, &payments).await.unwrap();
    assert!(store.linked_whole(&batch).await.unwrap());
    let moved = BatchOutcome::Moved {
        transaction_number: 71,
        return_number: None,
    };
    store.conclude_batch(&batch, moved).await.unwrap();
    let PageSettled::Page { settled, more } = store.settle_payments(&batch, 1).await.unwrap()
    else {
        panic!("a batch that moved settles");
    };
    assert_eq!((settled.len(), more), (1, true));
    store.note_return(&batch, 71, 72).await.unwrap();

    assert_eq!(
        store.settle_payments(&batch, 1).await.unwrap(),
        PageSettled::OfOtherFacts
    );
}
