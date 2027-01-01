mod support;

use std::collections::BTreeSet;

use jaypay_business_zone::BusinessZone;
use jaypay_common::metrics::Gauge;
use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::PgStore,
    },
    application::{Exports, SettlementUseCases},
    domain::{UnpaidPayment, UnpaidReason, payout_day},
};
use support::{Payment, rows_read};
use time::OffsetDateTime;

const EVERY_PAYMENT: i64 = 100_000;
const READ_AT_MOST: u64 = 300;
const REASONS_A_PAYMENT_WAITS_FOR: usize = 14;
const MERCHANTS: &str = "WITH added AS (INSERT INTO merchant \
         (merchant_id, fee_rate_basis_points, merchant_status) \
         SELECT number, 300, 'ACTIVE' FROM generate_series(1, 40) number RETURNING merchant_id) \
     INSERT INTO merchant_admission (merchant_id, business_number, representative_name, \
         account_registration, terms_accepted_at, admitted_by) \
     SELECT merchant_id, lpad(merchant_id::text, 10, '0'), 'Kim', merchant_id, now(), 'member' \
     FROM added WHERE merchant_id % 10 <> 1";
const PAYMENTS: &str = "INSERT INTO payment (request_id, request_membership_id, franchise_id, \
         request_price, fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at) \
     SELECT 'waits-' || number, 7, 1 + number % 40, 1000, 300, 30, 970, 'PAID', \
         now() - make_interval(hours => (number % 97)::int), \
         CASE WHEN number % 5 > 0 THEN now() - make_interval(hours => (number * 7 % 731)::int) END \
     FROM generate_series(1, $1::bigint) number";
const WHAT_HOLDS_THEM: &str = "\
    UPDATE payment SET settlement_hold = (ARRAY['LEDGER_REFUSED', 'PAYMENT_DEBIT_NOT_IN_LEDGER', \
            'PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT', 'PAYMENT_DEBIT_OF_ANOTHER_AMOUNT', \
            'PAYMENT_DEBIT_OF_ANOTHER_FEE', 'ENTRY_NOT_POSTABLE'])[1 + payment_id / 3 % 6] \
        WHERE payment_id % 3 = 0; \
    INSERT INTO merchant_reconciliation_mismatch (merchant_id, equation, expected, in_flight, found, \
            first_seen_at, last_checked_at) \
        SELECT merchant_id, 'SALES', 1, 0, 2, now(), now() FROM merchant WHERE merchant_id % 10 = 2; \
    INSERT INTO payout_block_read (block_id, merchant_number, cause, opened_at) \
        SELECT merchant_id, merchant_id, 'STAFF', now() FROM merchant WHERE merchant_id % 10 = 3; \
    INSERT INTO payout_batch (batch_id, merchant_id, payout_day, amount, payments, made_at) \
        SELECT gen_random_uuid(), merchant_id, current_date, 970, 1, now() FROM merchant; \
    INSERT INTO payout_batch_payment (batch_id, payment_id) \
        SELECT batch_id, payment_id FROM payment JOIN payout_batch ON merchant_id = franchise_id \
        WHERE payment_id % 7 = 0; \
    UPDATE payment SET payout_owed = 970, payout_offset = 0 \
        WHERE payment_id % 7 = 0 OR payment_id % 11 = 0; \
    INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
            merchant_share, reason, requester_kind, requester, refund_status, requested_at, \
            after_payout) \
        SELECT min(payment_id), franchise_id, 7, 'refund-' || franchise_id, 100000000, 0, 100000000, \
            'DUPLICATE', 'STAFF', 'manager-kim', \
            CASE WHEN franchise_id % 10 = 4 THEN 'REQUESTED' ELSE 'SUCCEEDED' END, now(), true \
        FROM payment WHERE franchise_id % 10 IN (4, 5) GROUP BY franchise_id; \
    UPDATE payment SET refunded_amount = 1000, refunded_fee = 30 \
        WHERE payment_id % 13 = 0 AND payout_owed IS NULL;";

async fn waiting(payments: i64) -> Payment {
    let service = Payment::start().await;
    sqlx::query(MERCHANTS)
        .execute(service.database.pool())
        .await
        .unwrap();
    sqlx::query(PAYMENTS)
        .bind(payments)
        .execute(service.database.pool())
        .await
        .unwrap();
    sqlx::raw_sql(WHAT_HOLDS_THEM)
        .execute(service.database.pool())
        .await
        .unwrap();
    sqlx::raw_sql("ANALYZE")
        .execute(service.database.pool())
        .await
        .unwrap();
    service
}

async fn each_payment_on_its_own(service: &Payment) -> Vec<UnpaidPayment> {
    let store = PgStore::new(
        service.database.clone(),
        Gauge::default(),
        UnpaidGauges::default(),
        MerchantReconciliationGauges::default(),
        BusinessZone::named("Asia/Tokyo").unwrap(),
    );
    let mut every = store.unpaid_after(None, EVERY_PAYMENT).await.unwrap();
    every.sort_by_key(|unpaid| (unpaid.payment.requested_at, unpaid.payment.id));
    every
}

fn gauges_of(every: &[UnpaidPayment], now: OffsetDateTime) -> Vec<(UnpaidReason, [i64; 3])> {
    let zone = BusinessZone::named("Asia/Tokyo").unwrap();
    UnpaidReason::ALL
        .into_iter()
        .map(|reason| {
            let of_the_reason: Vec<_> = every
                .iter()
                .filter(|unpaid| unpaid.reason == reason)
                .map(|unpaid| &unpaid.payment)
                .collect();
            let longest = |seconds: &dyn Fn(OffsetDateTime) -> i64| {
                of_the_reason
                    .iter()
                    .map(|payment| seconds(payment.paid_at()))
                    .max()
                    .unwrap_or_default()
            };
            (
                reason,
                [
                    of_the_reason.len() as i64,
                    longest(&|paid_at| (now - paid_at).whole_seconds().max(0)),
                    longest(&|paid_at| payout_day::overdue_seconds(&zone, paid_at, now)),
                ],
            )
        })
        .collect()
}

fn shown(metrics: &str, name: &str, reason: UnpaidReason) -> i64 {
    let series = format!("{name}{{reason=\"{}\"}} ", reason.as_str());
    metrics
        .lines()
        .find_map(|line| line.strip_prefix(&series))
        .unwrap_or_else(|| panic!("{series}"))
        .parse()
        .unwrap()
}

#[tokio::test]
async fn the_watch_and_a_page_read_no_more_rows_however_many_payments_wait() {
    let service = waiting(6_000).await;

    let ((), watched) = rows_read(service.watch()).await;
    assert_ne!(watched.iter().sum::<u64>(), 0);
    assert!(
        watched.iter().sum::<u64>() <= READ_AT_MOST,
        "the statements of a round of the watch read {watched:?} rows"
    );

    for reason in [
        None,
        Some(UnpaidReason::NotTried),
        Some(UnpaidReason::EntryNotPostable),
    ] {
        let (page, read) = rows_read(service.settlement.unpaid_page(reason, None, 51)).await;
        assert_eq!(page.unwrap().payments.len(), 51, "{reason:?}");
        assert!(
            read.iter().sum::<u64>() <= READ_AT_MOST,
            "the statements of a page of {reason:?} read {read:?} rows"
        );
    }
}

#[tokio::test]
async fn every_page_and_gauge_is_what_the_payments_read_one_by_one_give() {
    let service = waiting(3_000).await;
    let every = each_payment_on_its_own(&service).await;
    let reasons: BTreeSet<&str> = every.iter().map(|unpaid| unpaid.reason.as_str()).collect();
    assert_eq!(reasons.len(), REASONS_A_PAYMENT_WAITS_FOR, "{reasons:?}");
    let counted: Vec<(UnpaidReason, i64)> = UnpaidReason::ALL
        .into_iter()
        .map(|reason| {
            let payments = every.iter().filter(|unpaid| unpaid.reason == reason);
            (reason, payments.count() as i64)
        })
        .filter(|(_, payments)| *payments > 0)
        .collect();

    for reason in [None].into_iter().chain(UnpaidReason::ALL.map(Some)) {
        let expected: Vec<&UnpaidPayment> = every
            .iter()
            .filter(|unpaid| reason.is_none_or(|reason| unpaid.reason == reason))
            .collect();
        let mut listed = Vec::new();
        let mut after = None;
        loop {
            let page = service
                .settlement
                .unpaid_page(reason, after, 37)
                .await
                .unwrap();
            assert_eq!(page.total, expected.len() as i64, "{reason:?}");
            assert_eq!(page.by_reason, counted, "{reason:?}");
            assert_eq!(
                page.payments.len(),
                (expected.len() - listed.len()).min(37),
                "{reason:?}"
            );
            after = page
                .payments
                .last()
                .map(|last| (last.payment.requested_at, last.payment.id));
            listed.extend(page.payments);
            if after.is_none() {
                break;
            }
        }
        assert_eq!(listed.iter().collect::<Vec<_>>(), expected, "{reason:?}");
    }

    let before = gauges_of(&every, OffsetDateTime::now_utc());
    service.watch().await;
    let metrics = service.metrics().await;
    let after = gauges_of(&every, OffsetDateTime::now_utc());
    for ((reason, at_least), (_, at_most)) in before.into_iter().zip(after) {
        for (gauge, name) in [
            "jaypay_settlement_unpaid_payments",
            "jaypay_settlement_oldest_unpaid_payment_age_seconds",
            "jaypay_settlement_most_overdue_payout_seconds",
        ]
        .into_iter()
        .enumerate()
        {
            let found = shown(&metrics, name, reason);
            assert!(
                (at_least[gauge]..=at_most[gauge]).contains(&found),
                "{name} of {reason:?} is {found} and not {} to {}",
                at_least[gauge],
                at_most[gauge]
            );
        }
    }
}
