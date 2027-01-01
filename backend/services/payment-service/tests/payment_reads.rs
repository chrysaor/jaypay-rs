mod support;

use std::num::NonZeroUsize;

use payment_service::{
    adapter::{
        payment_reads::{Look, read_after, read_these},
        persistence::migrations,
    },
    domain::{
        CustomerPayment, PaymentStatus, Price,
        ledger_check::{CURRENCY, Debit, PaymentSeen},
        payout_progress::{MissingProof, NothingToPay, PayoutAmounts, PayoutProgress},
    },
};
use sqlx::{AssertSqlSafe, PgPool};
use support::Postgres;

async fn migrated(postgres: &Postgres) -> PgPool {
    let database = postgres.database().await;
    database.migrate(migrations()).await.unwrap();
    database.pool().clone()
}

async fn stored(pool: &PgPool, status: &str, price: i64, fee: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at) \
         VALUES (gen_random_uuid()::text, 7, 8, $1, 300, $2, $1 - $2, $3, now()) RETURNING payment_id",
    )
    .bind(price)
    .bind(fee)
    .bind(status)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn change(pool: &PgPool, id: i64, set: &str) {
    let done = sqlx::query(AssertSqlSafe(format!(
        "UPDATE payment SET {set} WHERE payment_id = $1"
    )))
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(done.rows_affected(), 1);
}

fn seen(id: i64, status: PaymentStatus, price: i64, fee: i64) -> (i64, Look) {
    let payment = PaymentSeen {
        id,
        status,
        debit: Debit::new(
            "7".to_owned(),
            "8".to_owned(),
            Price::new(price).unwrap(),
            fee,
            CURRENCY.to_owned(),
        )
        .unwrap(),
        refunded: 0,
        payout: match status {
            PaymentStatus::Settled if price == fee => unproven(
                0,
                0,
                None,
                MissingProof::OffsetNotInTheLedger { prepared: false },
            ),
            PaymentStatus::Settled => settled_without_a_movement(price - fee, None),
            PaymentStatus::Paid => PayoutProgress::NotStarted,
            PaymentStatus::Requested | PaymentStatus::Failed => {
                PayoutProgress::NothingToPay(NothingToPay::NotReceived)
            }
        },
    };
    (id, Ok(payment))
}

const FEE: Option<i64> = Some(3);

fn amounts(owed: i64, offset: i64, fee: Option<i64>) -> PayoutAmounts {
    PayoutAmounts { owed, offset, fee }
}

fn unproven(owed: i64, offset: i64, fee: Option<i64>, missing: MissingProof) -> PayoutProgress {
    PayoutProgress::Unproven {
        amounts: amounts(owed, offset, fee),
        missing,
    }
}

fn settled_without_a_movement(owed: i64, fee: Option<i64>) -> PayoutProgress {
    unproven(
        owed,
        0,
        fee,
        MissingProof::SettledWithoutAMovement { prepared: false },
    )
}

fn recorded(owed: i64, offset: i64, fee: Option<i64>, prepared: bool) -> PayoutProgress {
    PayoutProgress::Recorded {
        amounts: amounts(owed, offset, fee),
        prepared,
    }
}

fn paid_by_an_old_payout(owed: i64, offset: i64, fee: Option<i64>) -> PayoutProgress {
    PayoutProgress::PaidByAnOldPayout(amounts(owed, offset, fee))
}

fn in_a_batch(moved_by_the_bank: bool, came_back_before: usize) -> PayoutProgress {
    PayoutProgress::InABatch {
        amounts: amounts(97, 0, FEE),
        moved_by_the_bank,
        came_back_before,
    }
}

fn came_back() -> PayoutProgress {
    PayoutProgress::Returned {
        amounts: amounts(97, 0, FEE),
        transaction_number: 41,
        return_number: 42,
        came_back_before: 0,
    }
}

async fn seen_of(pool: &PgPool, id: i64) -> PaymentSeen {
    let mut read = read_these(pool, &[id]).await.unwrap();
    let of_the_range = read_after(pool, id - 1, id, 1).await.unwrap();
    assert_eq!(
        format!("{of_the_range:?}"),
        format!("{:?}", [(id, read[&id].clone())])
    );
    read.remove(&id).unwrap().unwrap()
}

async fn payout_of(pool: &PgPool, id: i64) -> PayoutProgress {
    seen_of(pool, id).await.payout
}

async fn payout_fee_of(pool: &PgPool, id: i64) -> Option<i64> {
    let payout = payout_of(pool, id).await;
    match payout.amounts() {
        Some(amounts) => amounts.fee,
        None => panic!("{payout:?}"),
    }
}

#[tokio::test]
async fn the_fee_of_a_payout_is_read_as_the_payment_keeps_it_and_as_none_when_it_keeps_none() {
    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    let id = stored(&pool, "SETTLED", 100, 3).await;
    assert_eq!(payout_fee_of(&pool, id).await, None);

    change(
        &pool,
        id,
        "payout_started_at = now(), payout_owed = 97, payout_offset = 0, payout_posted_at = now()",
    )
    .await;
    assert_eq!(payout_fee_of(&pool, id).await, None);

    change(&pool, id, "payout_fee = 2").await;
    assert_eq!(payout_fee_of(&pool, id).await, Some(2));

    change(&pool, id, "payout_fee = 0").await;
    assert_eq!(payout_fee_of(&pool, id).await, Some(0));
}

async fn attempted(pool: &PgPool, id: i64, attempt: i32, status: &str) {
    sqlx::query(
        "INSERT INTO old_payout (payout_id, public_id, request_id, payment_id, attempt, merchant_id, \
             amount, bank_name, bank_account_number, payout_status, requested_at, answered_at, \
             acknowledged_at, closed_without_the_bank) \
         SELECT (SELECT coalesce(max(payout_id), 0) + 1 FROM old_payout), gen_random_uuid(), \
             'settlement-' || $1 || CASE WHEN $2 > 1 THEN '-' || $2 ELSE '' END, $1, $2, 8, 97, \
             'KB', 'account', $3, now(), now(), now(), false",
    )
    .bind(id)
    .bind(attempt)
    .bind(status)
    .execute(pool)
    .await
    .unwrap();
}

async fn execute(pool: &PgPool, sql: &str, id: i64) {
    let done = sqlx::query(AssertSqlSafe(sql.to_owned()))
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(done.rows_affected(), 1, "{sql}");
}

#[tokio::test]
async fn a_range_of_ids_is_read_in_order_a_page_at_a_time_and_ends_at_its_last_id() {
    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    let mut ids = Vec::new();
    for price in 1..=6 {
        ids.push(stored(&pool, "PAID", price * 100, price).await);
    }
    sqlx::query("DELETE FROM payment WHERE payment_id = $1")
        .bind(ids.remove(2))
        .execute(&pool)
        .await
        .unwrap();

    let (first, last) = (ids[0], ids[3]);
    sqlx::query("UPDATE payment SET payout_posted_at = now() WHERE payment_id = $1")
        .bind(ids[1])
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("ANALYZE payment").execute(&pool).await.unwrap();
    let page = read_after(&pool, first, last, 2).await.unwrap();
    assert_eq!(
        page,
        [
            seen(ids[1], PaymentStatus::Paid, 200, 2),
            seen(ids[2], PaymentStatus::Paid, 400, 4)
        ]
    );
    let rest = read_after(&pool, ids[2], last, 2).await.unwrap();
    assert_eq!(rest, [seen(last, PaymentStatus::Paid, 500, 5)]);
    assert_eq!(read_after(&pool, last, last, 2).await.unwrap(), []);
}

#[tokio::test]
async fn the_payments_asked_for_are_read_with_their_status_and_one_that_is_not_there_is_left_out() {
    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    let mut expected = Vec::new();
    for (name, status, fee) in [
        ("REQUESTED", PaymentStatus::Requested, 0),
        ("PAID", PaymentStatus::Paid, 3),
        ("SETTLED", PaymentStatus::Settled, 100),
        ("FAILED", PaymentStatus::Failed, 3),
    ] {
        let id = stored(&pool, name, 100, fee).await;
        expected.push(seen(id, status, 100, fee));
    }
    stored(&pool, "PAID", 900, 9).await;
    let mut asked: Vec<i64> = expected.iter().map(|(id, _)| *id).collect();
    asked.push(i64::MAX);

    let read = read_these(&pool, &asked).await.unwrap();

    assert_eq!(read.into_iter().collect::<Vec<_>>(), expected);
}

#[tokio::test]
async fn only_a_change_of_what_is_judged_makes_a_payment_read_differently() {
    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    let id = stored(&pool, "PAID", 100, 3).await;
    let read = async || read_these(&pool, &[id]).await.unwrap();
    let before = read().await;

    for unjudged in [
        "settlement_hold = 'LEDGER_REFUSED', settlement_held_at = now()",
        "refunded_amount = 40, refunded_fee = 1, refund_count = 1",
        "sweep_attempts = sweep_attempts + 1",
        "close_requested_at = now()",
        "approved_at = now()",
        "payout_stale_owed = 97",
    ] {
        change(&pool, id, unjudged).await;
        assert_eq!(read().await, before, "{unjudged}");
    }
    for judged in [
        "payment_status = 'SETTLED'",
        "request_membership_id = 9",
        "franchise_id = 9",
        "refunded_amount = 0, refunded_fee = 0, refund_count = 0, fee = 4, payout = 96",
        "request_price = 101, payout = 97",
        "payment_status = 'PAID', payout_started_at = now(), payout_owed = 97, payout_offset = 0, \
         payout_fee = 4, payout_quote = payout_quote + 1",
        "payout_posted_at = now()",
        "payout_owed = 96",
        "payout_offset = 6",
        "payment_status = 'SETTLED'",
    ] {
        let earlier = read().await;
        change(&pool, id, judged).await;
        assert_ne!(read().await, earlier, "{judged}");
    }
}

#[tokio::test]
async fn a_payment_with_a_status_nobody_knows_is_told_by_name_and_the_others_are_read() {
    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    let first = stored(&pool, "PAID", 100, 3).await;
    let unknown = stored(&pool, "PAID", 100, 3).await;
    let last = stored(&pool, "FAILED", 100, 3).await;
    change(&pool, unknown, "payment_status = 'LOST'").await;

    let of_the_range = read_after(&pool, 0, last, 10).await.unwrap();
    let of_the_ids = read_these(&pool, &[first, unknown, last]).await.unwrap();

    assert_eq!(of_the_ids.into_iter().collect::<Vec<_>>(), of_the_range);
    let [before, (id, look), after] = &of_the_range[..] else {
        panic!("{of_the_range:?}");
    };
    assert_eq!(*before, seen(first, PaymentStatus::Paid, 100, 3));
    assert_eq!(*after, seen(last, PaymentStatus::Failed, 100, 3));
    assert_eq!(*id, unknown);
    let why = look.as_ref().unwrap_err().to_string();
    assert!(why.contains(&format!("payment {unknown} ")), "{why}");
    assert!(why.contains("\"LOST\""), "{why}");
}

#[tokio::test]
async fn what_a_payment_keeps_of_its_payout_is_read_with_the_payment() {
    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    let id = stored(&pool, "PAID", 100, 3).await;
    assert_eq!(payout_of(&pool, id).await, PayoutProgress::NotStarted);

    change(
        &pool,
        id,
        "payout_started_at = now(), payout_owed = 97, payout_offset = 7, payout_fee = 3",
    )
    .await;
    assert_eq!(payout_of(&pool, id).await, PayoutProgress::Quoted);

    change(&pool, id, "payout_posted_at = now()").await;
    assert_eq!(payout_of(&pool, id).await, recorded(97, 7, FEE, false));

    for (attempt, status, paid) in [
        (1, "REFUSED", false),
        (2, "CLOSED_AS_NOT_PAID", false),
        (3, "PAID", true),
    ] {
        attempted(&pool, id, attempt, status).await;
        let expected = if paid {
            paid_by_an_old_payout(97, 7, FEE)
        } else {
            recorded(97, 7, FEE, false)
        };
        assert_eq!(payout_of(&pool, id).await, expected);
    }
    for status in ["PAID_DESPITE_REFUSAL", "CLOSED_AS_PAID", "CLOSED_BUT_PAID"] {
        let other = stored(&pool, "PAID", 100, 3).await;
        attempted(&pool, other, 1, "NOT_SENT").await;
        assert_eq!(payout_of(&pool, other).await, PayoutProgress::Quoted);
        change(&pool, other, "payout_posted_at = now()").await;
        assert_eq!(payout_of(&pool, other).await, recorded(97, 0, None, false));
        attempted(&pool, other, 2, status).await;
        assert_eq!(
            payout_of(&pool, other).await,
            paid_by_an_old_payout(97, 0, None)
        );
    }

    change(&pool, id, "payment_status = 'SETTLED', settled_at = now()").await;
    assert_eq!(
        payout_of(&pool, id).await,
        paid_by_an_old_payout(97, 7, FEE)
    );
}

#[tokio::test]
async fn a_settled_payment_that_kept_no_payout_columns_is_read_as_recorded_with_what_it_owed() {
    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    let id = stored(&pool, "SETTLED", 100, 3).await;
    assert_eq!(
        payout_of(&pool, id).await,
        settled_without_a_movement(97, None)
    );

    attempted(&pool, id, 1, "PAID").await;
    assert_eq!(
        payout_of(&pool, id).await,
        paid_by_an_old_payout(97, 0, None)
    );

    change(
        &pool,
        id,
        "payout_owed = payout - refunded_amount + refunded_fee, payout_offset = 0, payout_fee = 3",
    )
    .await;
    change(
        &pool,
        id,
        "refunded_amount = 40, refunded_fee = 1, refund_count = 1",
    )
    .await;
    let seen = seen_of(&pool, id).await;
    assert_eq!(seen.payout, paid_by_an_old_payout(97, 0, FEE));
    assert_eq!(seen.refunded, 40);
}

#[tokio::test]
async fn a_prepared_payout_is_read_with_the_numbers_of_its_movement_and_of_its_return() {
    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    let id = stored(&pool, "PAID", 100, 3).await;
    change(
        &pool,
        id,
        "payout_started_at = now(), payout_owed = 97, payout_offset = 0, payout_fee = 3, \
         payout_posted_at = now()",
    )
    .await;

    execute(
        &pool,
        "INSERT INTO payout_preparation (payment_id) VALUES ($1)",
        id,
    )
    .await;
    assert_eq!(payout_of(&pool, id).await, recorded(97, 0, FEE, true));

    execute(
        &pool,
        "WITH made AS (INSERT INTO payout_batch (batch_id, merchant_id, payout_day, amount, payments, \
             made_at, linked_payments, linked_amount, linked_at) \
             SELECT gen_random_uuid(), franchise_id, current_date, 97, 1, now(), 1, 97, now() \
             FROM payment WHERE payment_id = $1 RETURNING batch_id) \
         INSERT INTO payout_batch_payment (batch_id, payment_id) SELECT batch_id, $1 FROM made",
        id,
    )
    .await;
    assert_eq!(payout_of(&pool, id).await, in_a_batch(false, 0));

    execute(
        &pool,
        "UPDATE payout_batch SET outcome = 'MOVED', concluded_at = now(), transaction_number = 41 \
         WHERE batch_id IN (SELECT batch_id FROM payout_batch_payment WHERE payment_id = $1)",
        id,
    )
    .await;
    assert_eq!(payout_of(&pool, id).await, in_a_batch(true, 0));

    change(&pool, id, "payment_status = 'SETTLED', settled_at = now()").await;
    assert_eq!(
        payout_of(&pool, id).await,
        unproven(97, 0, FEE, MissingProof::SettledBeforeItsBatch)
    );

    execute(
        &pool,
        "UPDATE payout_batch SET settled_to = $1, settled_payments = 1 \
         WHERE batch_id IN (SELECT batch_id FROM payout_batch_payment WHERE payment_id = $1)",
        id,
    )
    .await;
    assert_eq!(
        payout_of(&pool, id).await,
        PayoutProgress::PaidOut {
            amounts: amounts(97, 0, FEE),
            transaction_number: 41
        }
    );

    execute(
        &pool,
        "UPDATE payout_batch SET return_number = 42 \
         WHERE batch_id IN (SELECT batch_id FROM payout_batch_payment WHERE payment_id = $1)",
        id,
    )
    .await;
    assert_eq!(payout_of(&pool, id).await, came_back());

    execute(
        &pool,
        "UPDATE payment SET payment_status = 'PAID', settled_at = NULL WHERE payment_id = $1",
        id,
    )
    .await;
    assert_eq!(
        payout_of(&pool, id).await,
        came_back(),
        "a payment that was not settled when its batch came back"
    );

    attempted(&pool, id, 1, "REFUSED").await;
    assert_eq!(
        payout_of(&pool, id).await,
        unproven(
            97,
            0,
            FEE,
            MissingProof::BatchWithoutAPreparation {
                old_payout_paid: false
            }
        )
    );
}

const FIRST_BATCH: &str = "01920000-0000-7000-8000-000000000001";
const LATER_BATCH: &str = "01920000-0000-7000-8000-000000000002";

async fn linked_to(pool: &PgPool, id: i64, batch: &str, day: i32) {
    execute(
        pool,
        &format!(
            "WITH made AS (INSERT INTO payout_batch (batch_id, merchant_id, payout_day, amount, payments, \
                 made_at, linked_payments, linked_amount, linked_at) \
                 SELECT '{batch}', franchise_id, current_date + {day}, 97, 1, now(), 1, 97, now() \
                 FROM payment WHERE payment_id = $1 RETURNING batch_id) \
             INSERT INTO payout_batch_payment (batch_id, payment_id) SELECT batch_id, $1 FROM made"
        ),
        id,
    )
    .await;
}

#[tokio::test]
async fn a_payout_that_a_later_batch_sends_again_is_read_with_how_often_it_came_back() {
    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    let id = stored(&pool, "SETTLED", 100, 3).await;
    change(
        &pool,
        id,
        "payout_started_at = now(), payout_owed = 97, payout_offset = 0, payout_fee = 3, \
         payout_posted_at = now(), settled_at = now()",
    )
    .await;
    execute(
        &pool,
        "INSERT INTO payout_preparation (payment_id) VALUES ($1)",
        id,
    )
    .await;
    linked_to(&pool, id, FIRST_BATCH, 0).await;
    execute(
        &pool,
        &format!(
            "UPDATE payout_batch SET outcome = 'MOVED', concluded_at = now(), transaction_number = 41, \
                 return_number = 42, settled_to = $1, settled_payments = 1, settled_at = now() \
             WHERE batch_id = '{FIRST_BATCH}'"
        ),
        id,
    )
    .await;
    linked_to(&pool, id, LATER_BATCH, 1).await;
    assert_eq!(payout_of(&pool, id).await, in_a_batch(false, 1));

    execute(
        &pool,
        &format!(
            "UPDATE payout_batch SET outcome = 'MOVED', concluded_at = now(), transaction_number = 43 \
             WHERE batch_id = '{LATER_BATCH}' AND $1 > 0"
        ),
        id,
    )
    .await;
    assert_eq!(
        payout_of(&pool, id).await,
        in_a_batch(true, 1),
        "the payment was settled by the first batch, and the later one has not come to it"
    );

    execute(
        &pool,
        &format!(
            "UPDATE payout_batch SET settled_to = $1, settled_payments = 1, settled_at = now() \
             WHERE batch_id = '{LATER_BATCH}'"
        ),
        id,
    )
    .await;
    assert_eq!(
        payout_of(&pool, id).await,
        PayoutProgress::PaidAgain {
            amounts: amounts(97, 0, FEE),
            transaction_number: 43,
            came_back_before: NonZeroUsize::MIN
        }
    );

    execute(
        &pool,
        &format!(
            "UPDATE payout_batch SET outcome = 'REFUSED', settled_to = NULL, settled_payments = 0, \
                 settled_at = NULL, transaction_number = NULL \
             WHERE batch_id = '{LATER_BATCH}' AND $1 > 0"
        ),
        id,
    )
    .await;
    assert_eq!(payout_of(&pool, id).await, came_back());
}

const SETTLED_BEFORE: i64 = 30_000;

async fn many_settled_and_a_few_sent_back(pool: &PgPool) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
           fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at, settled_at, \
           payout_started_at, payout_posted_at, payout_owed, payout_offset, payout_fee) \
         SELECT 'settled-' || n, 7, 8 + n % 3, 100, 300, 3, 97, 'SETTLED', now(), now(), now(), \
           now(), now(), 97, 0, 3 FROM generate_series(1, {SETTLED_BEFORE}) n; \
         INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
           fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at) \
         SELECT 'paid-' || n, 7, 8 + n % 3, 100, 300, 3, 97, 'PAID', now(), now() - interval '2 days' \
         FROM generate_series(1, 20) n; \
         INSERT INTO payout_preparation (payment_id) SELECT payment_id FROM payment \
           WHERE payment_status = 'SETTLED'; \
         WITH added AS (INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
           SELECT number, 300, 'ACTIVE' FROM generate_series(8, 10) number RETURNING merchant_id) \
         INSERT INTO merchant_admission (merchant_id, business_number, representative_name, \
           account_registration, terms_accepted_at, admitted_by) \
         SELECT merchant_id, lpad(merchant_id::text, 10, '0'), 'Kim', merchant_id, now(), 'member' \
         FROM added; \
         INSERT INTO payout_batch (batch_id, merchant_id, payout_day, amount, payments, made_at, \
           linked_payments, linked_amount, linked_at, outcome, concluded_at, transaction_number, \
           settled_to, settled_payments, settled_at, return_number) \
         SELECT lpad(to_hex(day * 10 + merchant), 32, '0')::uuid, merchant, current_date - day, 4850, 50, \
           now(), 50, 4850, now(), 'MOVED', now(), day * 10 + merchant, {SETTLED_BEFORE}, 50, now(), \
           CASE WHEN day % 100 = 0 THEN day * 10 + merchant END \
         FROM generate_series(1, 200) day CROSS JOIN generate_series(8, 10) merchant; \
         INSERT INTO payout_batch_payment (batch_id, payment_id) \
         SELECT lpad(to_hex(((payment_id - 1) / 150 + 1) * 10 + franchise_id), 32, '0')::uuid, payment_id \
         FROM payment WHERE payment_status = 'SETTLED'; \
         ANALYZE"
    )))
    .execute(pool)
    .await
    .unwrap();
}

async fn plan_of(pool: &PgPool, mode: &str, types: &str, sql: &str, binds: &str) -> String {
    let mut transaction = pool.begin().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "SET LOCAL plan_cache_mode = {mode}; PREPARE asked ({types}) AS {sql}"
    )))
    .execute(&mut *transaction)
    .await
    .unwrap();
    let lines: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF) EXECUTE asked ({binds})"
    )))
    .persistent(false)
    .fetch_all(&mut *transaction)
    .await
    .unwrap();
    sqlx::raw_sql("DEALLOCATE asked")
        .execute(&mut *transaction)
        .await
        .unwrap();
    lines.join("\n")
}

#[tokio::test]
async fn the_merchants_that_are_due_are_found_without_reading_every_settled_payment() {
    use payment_service::adapter::persistence::MERCHANTS_DUE;

    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    many_settled_and_a_few_sent_back(&pool).await;

    let due: Vec<(i64, i64, i64, i64)> = sqlx::query_as(MERCHANTS_DUE)
        .bind(time::OffsetDateTime::now_utc().date())
        .bind("Asia/Tokyo")
        .bind(None::<i64>)
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        due,
        [(8, 6, 582, 9700), (9, 7, 679, 9700), (10, 7, 679, 9700)]
    );
    let of_one: Vec<(i64, i64, i64, i64)> = sqlx::query_as(MERCHANTS_DUE)
        .bind(time::OffsetDateTime::now_utc().date())
        .bind("Asia/Tokyo")
        .bind(9_i64)
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(of_one, [(9, 7, 679, 9700)]);

    for mode in ["force_generic_plan", "force_custom_plan"] {
        for merchant in ["NULL", "9"] {
            let plan = plan_of(
                &pool,
                mode,
                "date, text, bigint",
                MERCHANTS_DUE,
                &format!("current_date, 'Asia/Tokyo', {merchant}"),
            )
            .await;
            println!("{mode} {merchant}\n{plan}\n");
            assert!(!plan.contains("Seq Scan on payment "), "{plan}");
            assert!(!plan.contains("Seq Scan on payout_batch_payment"), "{plan}");
            let most = plan
                .lines()
                .filter_map(|line| line.split("Rows Removed by Filter: ").nth(1))
                .filter_map(|removed| removed.trim().parse::<i64>().ok())
                .max()
                .unwrap_or(0);
            assert!(most < 1_000, "{most}\n{plan}");
        }
    }
}

#[tokio::test]
async fn payments_are_read_with_their_batches_without_reading_every_batch_or_payment() {
    use payment_service::adapter::payment_reads::{A_PAGE, THESE};

    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    many_settled_and_a_few_sent_back(&pool).await;
    let sent_back: i64 = sqlx::query_scalar(
        "SELECT min(payment_id) FROM payout_batch_payment JOIN payout_batch USING (batch_id) \
         WHERE return_number IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let page = format!(
        "{}, {}, 500, ARRAY['SUCCEEDED']",
        sent_back - 1,
        SETTLED_BEFORE + 20
    );
    let these = format!(
        "ARRAY[{sent_back}, {}, 1]::bigint[], ARRAY['SUCCEEDED']",
        sent_back + 1
    );

    for mode in ["force_generic_plan", "force_custom_plan"] {
        for (types, sql, binds) in [
            ("bigint, bigint, bigint, text[]", A_PAGE, &page),
            ("bigint[], text[]", THESE, &these),
        ] {
            let plan = plan_of(&pool, mode, types, sql, binds).await;
            println!("{mode} {binds}\n{plan}\n");
            for table in [
                "payment",
                "payout_batch_payment",
                "payout_batch",
                "payout_preparation",
            ] {
                assert!(
                    !plan.lines().any(|line| line.contains("Seq Scan")
                        && line.contains(&format!("on {table} "))
                        && !line.contains("never executed")),
                    "{plan}"
                );
            }
            let most = plan
                .lines()
                .filter(|line| line.contains("payout_batch"))
                .filter_map(|line| line.split("rows=").nth(1))
                .filter_map(|rest| rest.split([' ', '.', ')']).next()?.parse::<i64>().ok())
                .max()
                .unwrap();
            assert!(most <= 1, "{most} rows\n{plan}");
        }
    }
}

#[tokio::test]
async fn a_payout_whose_attempts_were_handed_over_is_read_as_prepared_only_once_the_ledger_took_it()
{
    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    let id = stored(&pool, "PAID", 100, 3).await;
    change(
        &pool,
        id,
        "payout_started_at = now(), payout_owed = 97, payout_offset = 0, payout_fee = 3, \
         payout_posted_at = now()",
    )
    .await;
    attempted(&pool, id, 1, "REFUSED").await;
    execute(
        &pool,
        "INSERT INTO payout_preparation (payment_id) VALUES ($1)",
        id,
    )
    .await;
    assert_eq!(payout_of(&pool, id).await, recorded(97, 0, FEE, false));

    execute(
        &pool,
        "INSERT INTO old_payout_handover (payment_id, run_id, sent, attempts, staff, reason_code, reason) \
         VALUES ($1, gen_random_uuid(), 97, ARRAY['settlement-' || $1], 'operator-kim', 'CUTOVER', \
                 'Every attempt was proved not sent')",
        id,
    )
    .await;
    assert_eq!(payout_of(&pool, id).await, recorded(97, 0, FEE, false));

    execute(
        &pool,
        "UPDATE old_payout_handover SET handed_over_at = now() WHERE payment_id = $1",
        id,
    )
    .await;
    execute(
        &pool,
        "UPDATE payout_preparation SET batch_source = 'HANDOVER' WHERE payment_id = $1",
        id,
    )
    .await;
    assert_eq!(payout_of(&pool, id).await, recorded(97, 0, FEE, true));
}

#[tokio::test]
async fn a_payment_is_read_as_what_the_customer_paid_what_went_back_and_how_far_its_payout_is() {
    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    let id = stored(&pool, "PAID", 100, 3).await;
    let read = async || {
        let seen = seen_of(&pool, id).await;
        (seen.status.customer_payment(), seen.refunded, seen.payout)
    };
    let received = CustomerPayment::Received;
    assert_eq!(read().await, (received, 0, PayoutProgress::NotStarted));

    change(
        &pool,
        id,
        "refunded_amount = 40, refunded_fee = 1, refund_count = 1",
    )
    .await;
    assert_eq!(read().await, (received, 40, PayoutProgress::NotStarted));

    change(
        &pool,
        id,
        "refunded_amount = 100, refunded_fee = 3, refund_count = 2",
    )
    .await;
    let nothing_left = PayoutProgress::NothingToPay(NothingToPay::NothingLeft);
    assert_eq!(read().await, (received, 100, nothing_left));

    change(
        &pool,
        id,
        "refunded_amount = 0, refunded_fee = 0, refund_count = 0, payout_started_at = now(), \
         payout_owed = 97, payout_offset = 97, payout_fee = 3, payout_posted_at = now(), \
         payment_status = 'SETTLED', settled_at = now()",
    )
    .await;
    execute(
        &pool,
        "INSERT INTO payout_preparation (payment_id, batch_source) VALUES ($1, 'QUOTE')",
        id,
    )
    .await;
    let all_offset = PayoutProgress::AllOffset {
        owed: 97,
        fee: FEE,
        prepared: true,
    };
    assert_eq!(read().await, (received, 0, all_offset));

    change(&pool, id, "payout_offset = 0").await;
    linked_to(&pool, id, FIRST_BATCH, 0).await;
    execute(
        &pool,
        &format!(
            "UPDATE payout_batch SET outcome = 'MOVED', concluded_at = now(), transaction_number = 41, \
                 return_number = 42, settled_to = $1, settled_payments = 1, settled_at = now() \
             WHERE batch_id = '{FIRST_BATCH}'"
        ),
        id,
    )
    .await;
    assert_eq!(read().await, (received, 0, came_back()));
}
