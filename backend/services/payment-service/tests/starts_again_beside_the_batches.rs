mod support;

use jaypay_business_zone::BusinessZone;
use jaypay_common::metrics::Gauge;
use payment_service::{
    OLD_PAYOUTS_NOT_ENDED,
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::PgStore,
    },
    application::{Payments, PayoutBatches},
    domain::{
        MembershipId, QuoteDiscard,
        payout_batch::{BatchKept, BatchOutcome, PageSettled, PayoutBatch, QuotedForBatch},
    },
    upgrade,
};
use sqlx::{Connection, PgConnection};
use support::{Payment, old_payouts as old};
use time::{Date, Duration, Month, OffsetDateTime};
use uuid::Uuid;

const SENT: i64 = 970;

fn payout_day() -> Date {
    Date::from_calendar_date(2027, Month::January, 18).unwrap()
}

fn tokyo() -> BusinessZone {
    BusinessZone::named("Asia/Tokyo").unwrap()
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

async fn starts_again(service: &Payment, at: &str) {
    if let Err(refused) = upgrade(&service.postgres.database().await).await {
        panic!("{at}: {refused}");
    }
}

async fn approved_before_the_day(service: &Payment, merchant: &str) -> i64 {
    let payment = service.paid(merchant, SENT).await;
    sqlx::query("UPDATE payment SET approved_at = $2 WHERE payment_id = $1")
        .bind(payment)
        .bind(midnight_in_tokyo() - Duration::hours(1))
        .execute(service.database.pool())
        .await
        .unwrap();
    payment
}

async fn quote(store: &PgStore, merchant: &MembershipId) -> Vec<payment_service::domain::Payment> {
    match store
        .quote_for_a_batch(merchant, payout_day(), &tokyo(), 10)
        .await
        .unwrap()
    {
        QuotedForBatch::Payouts(payouts) => payouts,
        QuotedForBatch::NothingLeft => Vec::new(),
        other => panic!("{other:?}"),
    }
}

async fn change(service: &Payment, sql: &'static str, payment: i64) {
    let changed = sqlx::query(sql)
        .bind(payment)
        .execute(service.database.pool())
        .await
        .unwrap();
    assert_eq!(changed.rows_affected(), 1, "{sql}");
}

async fn batch_of(
    service: &Payment,
    store: &PgStore,
    merchant: &MembershipId,
    at: &str,
) -> (PayoutBatch, Vec<i64>) {
    let quoted = quote(store, merchant).await;
    assert!(!quoted.is_empty(), "{at}");
    starts_again(service, &format!("{at}: quoted")).await;
    let recorded: Vec<&payment_service::domain::Payment> = quoted.iter().collect();
    store
        .note_what_the_ledger_took(&[], &recorded)
        .await
        .unwrap();
    starts_again(service, &format!("{at}: recorded in the ledger")).await;
    let payments: Vec<i64> = quoted.iter().map(|payment| payment.id).collect();
    let batch = PayoutBatch {
        batch_id: Uuid::now_v7(),
        merchant: merchant.clone(),
        payout_day: payout_day(),
        amount: SENT * i64::try_from(payments.len()).unwrap(),
        payments: i64::try_from(payments.len()).unwrap(),
        made_at: midnight_in_tokyo(),
    };
    store.keep_batch(&batch).await.unwrap();
    starts_again(service, &format!("{at}: the batch is kept")).await;
    store.link_payments(&batch, &payments).await.unwrap();
    assert!(store.linked_whole(&batch).await.unwrap(), "{at}");
    starts_again(service, &format!("{at}: the batch is linked")).await;
    (batch, payments)
}

#[tokio::test]
async fn a_start_is_not_refused_at_any_state_a_batch_passes() {
    let service = Payment::start().await;
    let store = store(&service);

    let merchant = service.merchant().await;
    let member = MembershipId::parse(&merchant).unwrap();
    approved_before_the_day(&service, &merchant).await;
    approved_before_the_day(&service, &merchant).await;
    starts_again(&service, "paid and not quoted").await;
    let (moved, payments) = batch_of(&service, &store, &member, "a batch that moves").await;
    let outcome = BatchOutcome::Moved {
        transaction_number: 71,
        return_number: None,
    };
    assert_eq!(
        store.conclude_batch(&moved, outcome).await.unwrap(),
        BatchKept::Changed
    );
    starts_again(&service, "moved and not settled").await;
    let PageSettled::Page { settled, .. } = store.settle_payments(&moved, 1).await.unwrap() else {
        panic!("a batch that moved settles");
    };
    assert_eq!(settled.len(), 1);
    starts_again(&service, "settled by half").await;
    store.settle_payments(&moved, 10).await.unwrap();
    for payment in &payments {
        assert_eq!(service.status_of(*payment).await, "SETTLED");
    }
    starts_again(&service, "settled").await;
    assert_eq!(
        store.note_return(&moved, 71, 72).await.unwrap(),
        BatchKept::Changed
    );
    starts_again(&service, "returned").await;

    for (at, outcome) in [
        ("not sent", BatchOutcome::NotSent),
        (
            "refused",
            BatchOutcome::Refused {
                transaction_number: None,
            },
        ),
        (
            "cancelled",
            BatchOutcome::Cancelled {
                transaction_number: Some(81),
            },
        ),
        (
            "moved and returned at once",
            BatchOutcome::Moved {
                transaction_number: 91,
                return_number: Some(92),
            },
        ),
    ] {
        let merchant = service.merchant().await;
        let member = MembershipId::parse(&merchant).unwrap();
        approved_before_the_day(&service, &merchant).await;
        let (batch, _) = batch_of(&service, &store, &member, at).await;
        assert_eq!(
            store.conclude_batch(&batch, outcome).await.unwrap(),
            BatchKept::Changed,
            "{at}"
        );
        starts_again(&service, at).await;
        let again = store.payouts_to_ask_again(&member, 0, 10).await.unwrap();
        starts_again(&service, &format!("{at}: {} to pay again", again.len())).await;
        if !again.is_empty() {
            batch_of(&service, &store, &member, &format!("{at}: paid again")).await;
        }
    }

    let merchant = service.merchant().await;
    let member = MembershipId::parse(&merchant).unwrap();
    let dropped = approved_before_the_day(&service, &merchant).await;
    let quoted = quote(&store, &member).await;
    assert_eq!(
        store
            .discard_quote(dropped, quoted[0].payout_quote())
            .await
            .unwrap(),
        QuoteDiscard::Discarded
    );
    starts_again(&service, "the quote is dropped").await;
    quote(&store, &member).await;
    starts_again(&service, "quoted again").await;

    let merchant = service.merchant().await;
    let member = MembershipId::parse(&merchant).unwrap();
    let offset = approved_before_the_day(&service, &merchant).await;
    quote(&store, &member).await;
    change(
        &service,
        "UPDATE payment SET payout_offset = payout_owed, payout_posted_at = now() WHERE payment_id = $1",
        offset,
    )
    .await;
    starts_again(&service, "an offset took the whole payout").await;
    assert!(
        store
            .settle_what_the_offset_took_whole(offset)
            .await
            .unwrap()
    );
    starts_again(&service, "settled by the offset").await;
}

#[tokio::test]
async fn after_the_payouts_were_kept_a_start_reads_the_old_payouts_and_no_payment() {
    for left in [
        old::Left::QuotedAndNeverTried,
        old::Left::StartedAndNeverQuoted,
        old::Left::PreparedBy0_22_0,
    ] {
        let service = Payment::start().await;
        let mut connection = PgConnection::connect(&service.postgres.url).await.unwrap();
        left.left(&mut connection).await;

        upgrade(&service.postgres.database().await).await.unwrap();
    }
}

#[tokio::test]
async fn after_the_payouts_were_kept_an_old_payout_that_was_added_refuses_the_start() {
    let service = Payment::start().await;
    let mut connection = PgConnection::connect(&service.postgres.url).await.unwrap();
    old::Left::RefusedAndStillPaid.left(&mut connection).await;

    let refused = upgrade(&service.postgres.database().await)
        .await
        .unwrap_err()
        .to_string();

    assert!(
        refused.starts_with(&format!("{OLD_PAYOUTS_NOT_ENDED}: ")),
        "{refused}"
    );
    assert!(
        refused.contains("Left: 1 OLD_PAYOUT_CHANGED_SINCE_IT_WAS_KEPT ("),
        "{refused}"
    );
    assert!(!refused.contains("PAYMENT_NOT_PAID_OUT"), "{refused}");
    assert!(
        refused.contains("a database that was kept before"),
        "{refused}"
    );
}
