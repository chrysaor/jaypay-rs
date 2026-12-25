mod support;

use payment_service::{
    adapter::{
        payment_reads::{Look, read_after, read_these},
        persistence::migrations,
    },
    domain::{
        PaymentStatus, Price,
        ledger_check::{CURRENCY, Debit, PaymentSeen},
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
    };
    (id, Ok(payment))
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
        "payout_owed = 97, payout_offset = 0, payout_fee = 3, payout_quote = payout_quote + 1, \
         payout_started_at = now()",
        "payout_posted_at = now()",
        "settlement_hold = 'LEDGER_REFUSED', settlement_held_at = now()",
        "refunded_amount = 40, refunded_fee = 1, refund_count = 1",
        "sweep_attempts = sweep_attempts + 1",
        "close_requested_at = now()",
        "approved_at = now()",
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
