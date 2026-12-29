mod support;

use payment_service::{
    adapter::{
        payment_reads::{Look, read_after, read_these},
        persistence::migrations,
    },
    domain::{
        PaymentStatus, Price,
        ledger_check::{CURRENCY, Debit, PaymentSeen},
        payout_check::{PayoutSeen, Prepared, Recorded, Transfer},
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
        payout: match status {
            PaymentStatus::Settled => by_attempts(price - fee, 0, false),
            _ => PayoutSeen::NotStarted,
        },
    };
    (id, Ok(payment))
}

fn recorded(owed: i64, offset: i64, transfer: Transfer) -> PayoutSeen {
    PayoutSeen::Recorded(Recorded {
        owed,
        offset,
        transfer,
        sent_before: 0,
    })
}

fn by_attempts(owed: i64, offset: i64, paid: bool) -> PayoutSeen {
    recorded(owed, offset, Transfer::ByAttempts { paid })
}

async fn payout_of(pool: &PgPool, id: i64) -> PayoutSeen {
    let mut read = read_these(pool, &[id]).await.unwrap();
    let of_the_range = read_after(pool, id - 1, id, 1).await.unwrap();
    assert_eq!(of_the_range, [(id, read[&id].clone())]);
    read.remove(&id).unwrap().unwrap().payout
}

async fn attempted(pool: &PgPool, id: i64, attempt: i32, status: &str) {
    sqlx::query(
        "WITH sent AS (INSERT INTO payout (request_id, merchant_id, amount, bank_name, \
             bank_account_number, payout_status, requested_at, public_id) \
             VALUES (gen_random_uuid()::text, 8, 97, 'KB', 'account', $3, now(), gen_random_uuid()) \
             RETURNING payout_id) \
         INSERT INTO payout_payment (payout_id, payment_id, attempt) SELECT payout_id, $1, $2 FROM sent",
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
    assert_eq!(payout_of(&pool, id).await, PayoutSeen::NotStarted);

    change(
        &pool,
        id,
        "payout_started_at = now(), payout_owed = 97, payout_offset = 7, payout_fee = 3",
    )
    .await;
    assert_eq!(payout_of(&pool, id).await, PayoutSeen::Quoted);

    change(&pool, id, "payout_posted_at = now()").await;
    assert_eq!(payout_of(&pool, id).await, by_attempts(97, 7, false));

    for (attempt, status, paid) in [
        (1, "REFUSED", false),
        (2, "UNCONFIRMED", false),
        (3, "PAID", true),
    ] {
        attempted(&pool, id, attempt, status).await;
        assert_eq!(payout_of(&pool, id).await, by_attempts(97, 7, paid));
    }
    for status in ["PAID_DESPITE_REFUSAL", "CLOSED_AS_PAID", "CLOSED_BUT_PAID"] {
        let other = stored(&pool, "PAID", 100, 3).await;
        attempted(&pool, other, 1, "NOT_SENT").await;
        assert_eq!(payout_of(&pool, other).await, PayoutSeen::Quoted);
        change(&pool, other, "payout_posted_at = now()").await;
        assert_eq!(payout_of(&pool, other).await, by_attempts(97, 0, false));
        attempted(&pool, other, 2, status).await;
        assert_eq!(payout_of(&pool, other).await, by_attempts(97, 0, true));
    }

    change(&pool, id, "payment_status = 'SETTLED', settled_at = now()").await;
    assert_eq!(payout_of(&pool, id).await, by_attempts(97, 7, true));
}

#[tokio::test]
async fn a_settled_payment_that_kept_no_payout_columns_is_read_as_recorded_with_what_it_owed() {
    let postgres = Postgres::start().await;
    let pool = migrated(&postgres).await;
    let id = stored(&pool, "SETTLED", 100, 3).await;
    assert_eq!(payout_of(&pool, id).await, by_attempts(97, 0, false));

    attempted(&pool, id, 1, "PAID").await;
    assert_eq!(payout_of(&pool, id).await, by_attempts(97, 0, true));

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
    assert_eq!(payout_of(&pool, id).await, by_attempts(97, 0, true));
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
    let prepared = |prepared: Prepared| recorded(97, 0, Transfer::Prepared(prepared));

    execute(
        &pool,
        "INSERT INTO payout_preparation (payment_id) VALUES ($1)",
        id,
    )
    .await;
    assert_eq!(payout_of(&pool, id).await, prepared(Prepared::Waiting));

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
    assert_eq!(payout_of(&pool, id).await, prepared(Prepared::Waiting));

    execute(
        &pool,
        "UPDATE payout_batch SET outcome = 'MOVED', concluded_at = now(), transaction_number = 41 \
         WHERE batch_id IN (SELECT batch_id FROM payout_batch_payment WHERE payment_id = $1)",
        id,
    )
    .await;
    assert_eq!(payout_of(&pool, id).await, prepared(Prepared::Waiting));

    change(&pool, id, "payment_status = 'SETTLED', settled_at = now()").await;
    assert_eq!(payout_of(&pool, id).await, prepared(Prepared::Waiting));

    execute(
        &pool,
        "UPDATE payout_batch SET settled_to = $1, settled_payments = 1 \
         WHERE batch_id IN (SELECT batch_id FROM payout_batch_payment WHERE payment_id = $1)",
        id,
    )
    .await;
    assert_eq!(
        payout_of(&pool, id).await,
        prepared(Prepared::Moved {
            transaction_number: 41
        })
    );

    execute(
        &pool,
        "UPDATE payout_batch SET return_number = 42 \
         WHERE batch_id IN (SELECT batch_id FROM payout_batch_payment WHERE payment_id = $1)",
        id,
    )
    .await;
    assert_eq!(
        payout_of(&pool, id).await,
        prepared(Prepared::Returned {
            transaction_number: 41,
            return_number: 42
        })
    );

    execute(
        &pool,
        "UPDATE payment SET payment_status = 'PAID', settled_at = NULL WHERE payment_id = $1",
        id,
    )
    .await;
    assert_eq!(
        payout_of(&pool, id).await,
        prepared(Prepared::Returned {
            transaction_number: 41,
            return_number: 42
        }),
        "a payment that was not settled when its batch came back"
    );

    attempted(&pool, id, 1, "UNCONFIRMED").await;
    assert_eq!(payout_of(&pool, id).await, by_attempts(97, 0, false));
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
    let again = |transfer: Prepared| {
        PayoutSeen::Recorded(Recorded {
            owed: 97,
            offset: 0,
            transfer: Transfer::Prepared(transfer),
            sent_before: 1,
        })
    };

    linked_to(&pool, id, LATER_BATCH, 1).await;
    assert_eq!(payout_of(&pool, id).await, again(Prepared::Waiting));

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
        again(Prepared::Waiting),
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
        again(Prepared::Moved {
            transaction_number: 43
        })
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
    assert_eq!(
        payout_of(&pool, id).await,
        recorded(
            97,
            0,
            Transfer::Prepared(Prepared::Returned {
                transaction_number: 41,
                return_number: 42
            })
        )
    );
}
