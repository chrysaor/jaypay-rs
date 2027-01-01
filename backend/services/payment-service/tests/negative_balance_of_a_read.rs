mod support;

use std::{collections::BTreeSet, time::Duration};

use jaypay_business_zone::BusinessZone;
use jaypay_common::{database::Database, metrics::Gauge};
use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::{PgStore, migrations},
    },
    application::{Exports, Payments, PayoutBatches, Payouts},
    domain::{MembershipId, Period, ReceivedFilter, UnpaidReason},
};
use sqlx::{Connection, PgConnection};
use support::Postgres;
use time::{Date, Month};
use tokio::time::sleep;

const REFUND_OPEN: &str = "(payment.payout_owed IS NULL AND (EXISTS (SELECT 1 FROM refund \
     WHERE refund.payment_id = payment.payment_id \
       AND refund.refund_status IN ('REQUESTED', 'AWAITING_APPROVAL', 'NO_WALLET_TO_RECEIVE')) \
     OR EXISTS (SELECT 1 FROM refund WHERE refund.merchant_id = payment.franchise_id \
       AND refund.after_payout \
       AND refund.refund_status IN ('REQUESTED', 'AWAITING_APPROVAL', 'NO_WALLET_TO_RECEIVE'))))";
const OWES_A_PAYOUT: &str = "(payment.payout_owed IS NOT NULL \
     OR payment.payout - payment.refunded_amount + payment.refunded_fee > 0)";
const NEGATIVE_PAYMENT_BY_PAYMENT: &str = "(payment.payout_owed IS NULL \
     AND CASE WHEN EXISTS (SELECT 1 FROM refund \
         WHERE refund.merchant_id = payment.franchise_id AND refund.after_payout) \
     THEN (SELECT coalesce(sum(owing.payout - owing.refunded_amount + owing.refunded_fee), 0) \
           FROM payment owing WHERE owing.franchise_id = payment.franchise_id \
             AND owing.payment_status = 'PAID' AND owing.payout_owed IS NULL \
             AND owing.payout - owing.refunded_amount + owing.refunded_fee > 0) \
         < ((SELECT coalesce(sum(owed.merchant_share), 0) FROM refund owed \
             WHERE owed.merchant_id = payment.franchise_id AND owed.after_payout \
               AND owed.refund_status IN \
                   ('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED', 'NO_WALLET_TO_RECEIVE')) \
            - (SELECT coalesce(sum(kept.payout_offset), 0) FROM payment kept \
               WHERE kept.franchise_id = payment.franchise_id AND kept.payout_offset IS NOT NULL)) \
     ELSE false END)";
const MERCHANTS: &str = "WITH added AS (INSERT INTO merchant \
         (merchant_id, fee_rate_basis_points, merchant_status) \
         SELECT number, 300, 'ACTIVE' FROM generate_series(1, $1::bigint) number RETURNING merchant_id) \
     INSERT INTO merchant_admission (merchant_id, business_number, representative_name, \
         account_registration, terms_accepted_at, admitted_by) \
     SELECT merchant_id, lpad(merchant_id::text, 10, '0'), 'Kim', merchant_id, now(), 'member' \
     FROM added";
const REFUND: &str = "INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, \
         fee_back, merchant_share, reason, requester_kind, requester, refund_status, requested_at, \
         after_payout) \
     SELECT payment_id, franchise_id, 7, 'refund-' || payment_id, share, 0, share, 'DUPLICATE', \
         'STAFF', 'manager-kim', status, now(), after_payout ";
const MANY: i64 = 400;

async fn store(postgres: &Postgres) -> (Database, PgStore) {
    let database = postgres.database().await;
    let store = PgStore::new(
        database.clone(),
        Gauge::default(),
        UnpaidGauges::default(),
        MerchantReconciliationGauges::default(),
        BusinessZone::named("Asia/Tokyo").unwrap(),
    );
    (database, store)
}

async fn run(database: &Database, sql: String) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(database.pool())
        .await
        .unwrap();
}

async fn merchants(database: &Database, count: i64) {
    sqlx::query(MERCHANTS)
        .bind(count)
        .execute(database.pool())
        .await
        .unwrap();
}

async fn ids(database: &Database, condition: &str) -> BTreeSet<i64> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT payment_id FROM payment WHERE payment_status = 'PAID' AND {condition}"
    )))
    .fetch_all(database.pool())
    .await
    .unwrap()
    .into_iter()
    .collect()
}

fn day_after_all() -> Date {
    Date::from_calendar_date(2100, Month::January, 4).unwrap()
}

fn tokyo() -> BusinessZone {
    BusinessZone::named("Asia/Tokyo").unwrap()
}

fn received_by(merchant: i64) -> ReceivedFilter {
    ReceivedFilter {
        merchant: MembershipId::parse(&merchant.to_string()).unwrap(),
        period: Period {
            from: None,
            to: None,
        },
        status: None,
        order_id: None,
        public_id: None,
    }
}

async fn every_read_agrees_with_the_sums_of_each_payment(
    database: &Database,
    store: &PgStore,
    merchants: i64,
) -> (BTreeSet<i64>, BTreeSet<i64>) {
    let payable = ids(
        database,
        &format!("{OWES_A_PAYOUT} AND NOT {REFUND_OPEN} AND NOT {NEGATIVE_PAYMENT_BY_PAYMENT}"),
    )
    .await;
    let negative = format!("NOT {REFUND_OPEN} AND {NEGATIVE_PAYMENT_BY_PAYMENT}");
    let negative_in_a_list_of_the_merchant = ids(database, &negative).await;
    let negative = ids(database, &format!("{OWES_A_PAYOUT} AND {negative}")).await;

    let read: BTreeSet<i64> = store
        .payable_after(None, MANY)
        .await
        .unwrap()
        .iter()
        .map(|payment| payment.id)
        .collect();
    assert_eq!(read, payable);
    assert_eq!(store.payable_count().await.unwrap(), payable.len() as i64);
    let of_the_day: i64 = store
        .merchants_due(day_after_all(), &tokyo())
        .await
        .unwrap()
        .iter()
        .map(|due| due.new_payments)
        .sum();
    let not_started = ids(database, "payment.payout_owed IS NULL").await;
    assert_eq!(
        of_the_day,
        payable.intersection(&not_started).count() as i64
    );
    let mut paged = BTreeSet::new();
    let mut after = None;
    loop {
        let page = store.payable_after(after, 7).await.unwrap();
        paged.extend(page.iter().map(|payment| payment.id));
        match page.last() {
            Some(last) => after = Some((last.requested_at, last.id)),
            None => break,
        }
    }
    assert_eq!(paged, payable);

    let unpaid: BTreeSet<i64> = store
        .unpaid_after(None, MANY)
        .await
        .unwrap()
        .iter()
        .filter(|waiting| waiting.reason == UnpaidReason::MerchantBalanceNegative)
        .map(|waiting| waiting.payment.id)
        .collect();
    assert_eq!(unpaid, negative);
    let mut received = BTreeSet::new();
    for merchant in 1..=merchants {
        received.extend(
            store
                .received(&received_by(merchant), None, 1000)
                .await
                .unwrap()
                .iter()
                .filter(|payment| payment.unpaid == Some(UnpaidReason::MerchantBalanceNegative))
                .map(|payment| payment.payment.id),
        );
    }
    assert_eq!(received, negative_in_a_list_of_the_merchant);
    (payable, negative)
}

#[tokio::test]
async fn every_read_finds_the_negative_merchants_that_the_sums_of_each_payment_find() {
    const OF_A_SEED: i64 = 40;
    let postgres = Postgres::start().await;
    let (database, store) = store(&postgres).await;
    database.migrate(migrations()).await.unwrap();
    merchants(&database, OF_A_SEED).await;
    for seed in 1..=8 {
        run(
            &database,
            format!(
                "TRUNCATE payment, refund CASCADE; SELECT setseed(0.{seed}); \
                 INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
                     fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at, \
                     refunded_amount, refunded_fee, payout_owed, payout_offset) \
                 SELECT 'seed-' || number, 7, 1 + number % {OF_A_SEED}, 1000, 300, 30, 970, status, \
                     now() - make_interval(secs => number % 5), now(), \
                     CASE WHEN refunded < 0.2 THEN 1000 WHEN refunded < 0.4 THEN 400 ELSE 0 END, \
                     CASE WHEN refunded < 0.2 THEN 30 WHEN refunded < 0.4 THEN 12 ELSE 0 END, \
                     CASE WHEN started THEN 970 END, \
                     CASE WHEN started AND kept < 0.7 THEN floor(kept * 970) END \
                 FROM (SELECT number, random() AS refunded, random() AS kept, \
                              (ARRAY['PAID', 'PAID', 'PAID', 'SETTLED', 'FAILED', 'REQUESTED']) \
                                  [1 + floor(random() * 6)] AS status, random() < 0.3 AS started \
                       FROM generate_series(1, 400) number) made; \
                 {REFUND} FROM (SELECT payment.*, floor(100 + random() * 3000) AS share, \
                      CASE WHEN franchise_id % 4 = 0 AND random() < 0.2 \
                           THEN (ARRAY['REQUESTED', 'AWAITING_APPROVAL', 'NO_WALLET_TO_RECEIVE']) \
                               [1 + floor(random() * 3)] \
                           ELSE (ARRAY['SUCCEEDED', 'REFUSED']) \
                               [1 + floor(random() * 2)] END AS status, \
                      random() < 0.7 AS after_payout FROM payment WHERE franchise_id % 5 <> 0) made \
                 WHERE random() < 0.4;"
            ),
        )
        .await;
        let (payable, negative) =
            every_read_agrees_with_the_sums_of_each_payment(&database, &store, OF_A_SEED).await;
        assert!(payable.len() > 10, "seed {seed}: {}", payable.len());
        assert!(negative.len() > 10, "seed {seed}: {}", negative.len());
    }
}

#[tokio::test]
async fn a_merchant_is_negative_from_one_won_more_than_it_is_owed_after_what_was_kept_back() {
    let postgres = Postgres::start().await;
    let (database, store) = store(&postgres).await;
    database.migrate(migrations()).await.unwrap();
    let cases = [
        ("SUCCEEDED", 970, 0, true),
        ("SUCCEEDED", 971, 0, false),
        ("SUCCEEDED", 1070, 100, true),
        ("SUCCEEDED", 1071, 100, false),
        ("REFUSED", 5000, 0, true),
    ];
    merchants(&database, cases.len() as i64).await;
    let mut expected = BTreeSet::new();
    for (merchant, (status, share, kept, paid)) in (1..).zip(cases) {
        let started: i64 = 1_000_000 + merchant;
        run(
            &database,
            format!(
                "INSERT INTO payment (payment_id, request_id, request_membership_id, franchise_id, \
                     request_price, fee_rate_basis_points, fee, payout, payment_status, requested_at, \
                     approved_at, payout_owed, payout_offset) \
                 VALUES ({merchant}, 'waits-{merchant}', 7, {merchant}, 1000, 300, 30, 970, 'PAID', \
                         now(), now(), NULL, NULL), \
                        ({started}, 'settled-{merchant}', 7, {merchant}, 1000, 300, 30, 970, \
                         'SETTLED', now(), now(), 970, {kept}); \
                 {REFUND} FROM (SELECT payment.*, {share} AS share, '{status}' AS status, \
                                       true AS after_payout FROM payment \
                                WHERE payment_id = {started}) made;"
            ),
        )
        .await;
        if paid {
            expected.insert(merchant);
        }
    }

    let (payable, negative) =
        every_read_agrees_with_the_sums_of_each_payment(&database, &store, cases.len() as i64)
            .await;

    assert_eq!(payable, expected);
    assert_eq!(negative, BTreeSet::from([2, 4]));
}

async fn payments_read(watch: &mut PgConnection) -> i64 {
    for _ in 0..200 {
        let others: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE backend_type = 'client backend' AND pid <> pg_backend_pid()",
        )
        .fetch_one(&mut *watch)
        .await
        .unwrap();
        if others == 0 {
            return sqlx::query_scalar(
                "SELECT (seq_tup_read + coalesce(idx_tup_fetch, 0))::bigint \
                 FROM pg_stat_user_tables WHERE relname = 'payment'",
            )
            .fetch_one(watch)
            .await
            .unwrap();
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("another connection stays open");
}

#[tokio::test]
async fn a_read_adds_up_the_payments_of_a_merchant_once_however_many_of_them_wait() {
    let postgres = Postgres::start().await;
    let (database, _) = store(&postgres).await;
    database.migrate(migrations()).await.unwrap();
    merchants(&database, 3).await;
    run(
        &database,
        format!(
            "ALTER TABLE payment SET (autovacuum_enabled = false); \
             INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
                 fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at) \
             SELECT 'waits-' || number, 7, 1 + number % 2, 1000, 300, 30, 970, 'PAID', now(), now() \
             FROM generate_series(1, {MANY}) number; \
             {REFUND} FROM (SELECT payment.*, 100 AS share, 'SUCCEEDED' AS status, \
                                   true AS after_payout FROM payment \
                            WHERE payment_id IN (1, 2)) made; \
             ANALYZE;"
        ),
    )
    .await;
    database.pool().close().await;
    let mut watch = PgConnection::connect(&postgres.url).await.unwrap();

    for read in [
        "a page",
        "the count",
        "a day",
        "unpaid",
        "unpaid counted",
        "unpaid page",
        "received",
    ] {
        let before = payments_read(&mut watch).await;
        let (database, store) = store(&postgres).await;
        let found = match read {
            "a page" => store.payable_after(None, MANY).await.unwrap().len() as i64,
            "the count" => store.payable_count().await.unwrap(),
            "a day" => store
                .merchants_due(day_after_all(), &tokyo())
                .await
                .unwrap()
                .iter()
                .map(|due| due.new_payments)
                .sum(),
            "unpaid" => store.unpaid_after(None, MANY).await.unwrap().len() as i64,
            "unpaid counted" => store
                .unpaid_by_reason()
                .await
                .unwrap()
                .iter()
                .map(|counted| counted.payments)
                .sum(),
            "unpaid page" => {
                let page = store.unpaid_page(None, None, MANY).await.unwrap();
                page.payments.len() as i64
            }
            _ => {
                2 * store
                    .received(&received_by(1), None, MANY)
                    .await
                    .unwrap()
                    .len() as i64
            }
        };
        assert_eq!(found, MANY, "{read}");
        database.pool().close().await;
        let looked_at = payments_read(&mut watch).await - before;
        assert!(
            (MANY / 2..=MANY * 5).contains(&looked_at),
            "{read} looked at {looked_at} payments for {MANY} that wait"
        );
    }
}
