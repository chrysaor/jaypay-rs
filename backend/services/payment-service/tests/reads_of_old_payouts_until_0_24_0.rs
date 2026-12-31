mod support;

use payment_service::{
    adapter::{payment_reads, persistence},
    domain::PayoutStatus,
    upgrade,
};
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use support::{Postgres, old_payouts as old};

const LAST_MIGRATION_BEFORE_THE_OLD_PAYOUTS_ARE_KEPT: i64 = 82;
const THE_OLD_TABLES: [&str; 2] = ["payout", "payout_payment"];
const A_ROLE_WITHOUT_THE_OLD_TABLES: &str = "reads_what_is_kept";
const GIVEN_UP_AFTER: i32 = 3;

macro_rules! before_the_old_payouts_were_kept {
    ($read:literal) => {
        include_str!(concat!(
            "fixtures/reads_before_the_old_payouts_were_kept/",
            $read,
            ".sql"
        ))
    };
}

const PAID_AND_NOT_PAID_OUT: &str = before_the_old_payouts_were_kept!("paid_and_not_paid_out");
const RECEIVED_BY_A_MERCHANT: &str = before_the_old_payouts_were_kept!("received_by_a_merchant");
const OLD_PAYOUTS_OF_A_STATUS: &str = before_the_old_payouts_were_kept!("old_payouts_of_a_status");
const OLD_PAYOUTS_OF_A_MERCHANT: &str =
    before_the_old_payouts_were_kept!("old_payouts_of_a_merchant");
const PAYMENT_BOOKS: &str = before_the_old_payouts_were_kept!("payment_books");
const WHAT_PROVES_THE_QUOTE: &str = before_the_old_payouts_were_kept!("what_proves_the_quote");
const QUOTE_OF_A_PAYMENT_THAT_WAS_PAID_OUT: &str =
    before_the_old_payouts_were_kept!("quote_of_a_payment_that_was_paid_out");
const DISCARD_THE_QUOTE_OF_NO_BATCH: &str =
    before_the_old_payouts_were_kept!("discard_the_quote_of_no_batch");
const PAYOUTS_SELECTED: &str = before_the_old_payouts_were_kept!("payouts_selected");
const A_PAGE_OF_PAYMENTS: &str = before_the_old_payouts_were_kept!("a_page_of_payments");
const THESE_PAYMENTS: &str = before_the_old_payouts_were_kept!("these_payments");

const THE_READS_THAT_MOVED: [(&str, &str); 11] = [
    ("PAID_AND_NOT_PAID_OUT", persistence::PAID_AND_NOT_PAID_OUT),
    (
        "RECEIVED_BY_A_MERCHANT",
        persistence::RECEIVED_BY_A_MERCHANT,
    ),
    (
        "OLD_PAYOUTS_OF_A_STATUS",
        persistence::OLD_PAYOUTS_OF_A_STATUS,
    ),
    (
        "OLD_PAYOUTS_OF_A_MERCHANT",
        persistence::OLD_PAYOUTS_OF_A_MERCHANT,
    ),
    ("PAYMENT_BOOKS", persistence::PAYMENT_BOOKS),
    ("WHAT_PROVES_THE_QUOTE", persistence::WHAT_PROVES_THE_QUOTE),
    (
        "QUOTE_OF_A_PAYMENT_THAT_WAS_PAID_OUT",
        persistence::QUOTE_OF_A_PAYMENT_THAT_WAS_PAID_OUT,
    ),
    (
        "DISCARD_THE_QUOTE_OF_NO_BATCH",
        persistence::DISCARD_THE_QUOTE_OF_NO_BATCH,
    ),
    ("PAYOUTS_SELECTED", persistence::PAYOUTS_SELECTED),
    ("A_PAGE", payment_reads::A_PAGE),
    ("THESE", payment_reads::THESE),
];

macro_rules! rows {
    ($connection:expr, $sql:expr $(, $bound:expr)*) => {
        sqlx::query_scalar::<_, String>(AssertSqlSafe(format!(
            "SELECT to_jsonb(read)::text FROM ({}) read",
            $sql
        )))
        $(.bind($bound))*
        .fetch_all(&mut $connection)
        .await
        .unwrap()
    };
}

macro_rules! changed {
    ($connection:expr, $sql:expr $(, $bound:expr)*) => {{
        let mut undone = $connection.begin().await.unwrap();
        let changed = sqlx::query($sql)
            $(.bind($bound))*
            .execute(&mut *undone)
            .await
            .unwrap()
            .rows_affected();
        undone.rollback().await.unwrap();
        changed
    }};
}

struct Kept {
    _postgres: Postgres,
    as_before: PgConnection,
    as_now: PgConnection,
    payments: Vec<i64>,
    merchants: Vec<i64>,
}

fn moved_money() -> Vec<&'static str> {
    PayoutStatus::ALL
        .into_iter()
        .filter(|status| status.moved_money())
        .map(PayoutStatus::as_str)
        .collect()
}

async fn kept() -> Kept {
    let postgres = Postgres::start().await;
    let mut as_before =
        old::migrated_to(&postgres, LAST_MIGRATION_BEFORE_THE_OLD_PAYOUTS_ARE_KEPT).await;
    old::ended(&mut as_before).await;
    old::of_the_batches(&mut as_before).await;
    upgrade(&postgres.database().await).await.unwrap();
    for statement in [
        format!("CREATE ROLE {A_ROLE_WITHOUT_THE_OLD_TABLES}"),
        format!("GRANT ALL ON ALL TABLES IN SCHEMA public TO {A_ROLE_WITHOUT_THE_OLD_TABLES}"),
        format!(
            "REVOKE ALL ON {} FROM {A_ROLE_WITHOUT_THE_OLD_TABLES}",
            THE_OLD_TABLES.join(", ")
        ),
    ] {
        sqlx::raw_sql(AssertSqlSafe(statement))
            .execute(&mut as_before)
            .await
            .unwrap();
    }
    let mut as_now = PgConnection::connect(&postgres.url).await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!(
        "SET ROLE {A_ROLE_WITHOUT_THE_OLD_TABLES}"
    )))
    .execute(&mut as_now)
    .await
    .unwrap();
    let payments = sqlx::query_scalar("SELECT payment_id FROM payment ORDER BY payment_id")
        .fetch_all(&mut as_before)
        .await
        .unwrap();
    let merchants =
        sqlx::query_scalar("SELECT DISTINCT franchise_id FROM payment ORDER BY franchise_id")
            .fetch_all(&mut as_before)
            .await
            .unwrap();
    Kept {
        _postgres: postgres,
        as_before,
        as_now,
        payments,
        merchants,
    }
}

const THE_LAST_PAYOUT_OF_THE_OLD_SENDER: [&str; 3] = [
    "last_payout_id",
    "last_payout_status",
    "last_payout_bank_silent",
];

fn without_the_last_payout(rows: Vec<String>) -> Vec<String> {
    without(&THE_LAST_PAYOUT_OF_THE_OLD_SENDER, rows)
}

const NAMED_SINCE_THE_OLD_SENDER_IS_GONE: [&str; 1] = ["quoted_outside_the_batches"];

fn without_what_is_named_since(rows: Vec<String>) -> Vec<String> {
    without(&NAMED_SINCE_THE_OLD_SENDER_IS_GONE, rows)
}

fn without(dropped: &[&str], rows: Vec<String>) -> Vec<String> {
    rows.into_iter()
        .map(|row| {
            let mut read: serde_json::Value = serde_json::from_str(&row).unwrap();
            let columns = read.as_object_mut().unwrap();
            for column in dropped {
                assert!(columns.remove(*column).is_some(), "{column}: {row}");
            }
            read.to_string()
        })
        .collect()
}

fn the_same(read: &str, before: &[String], now: &[String]) {
    assert_eq!(before.len(), now.len(), "{read}");
    for (before, now) in before.iter().zip(now) {
        let before: serde_json::Value = serde_json::from_str(before).unwrap();
        let now: serde_json::Value = serde_json::from_str(now).unwrap();
        assert_eq!(before, now, "{read}");
    }
}

#[test]
fn no_read_that_moved_names_an_old_table() {
    for (name, read) in THE_READS_THAT_MOVED {
        let words: Vec<&str> = read
            .split(|letter: char| !letter.is_alphanumeric() && letter != '_' && letter != '.')
            .collect();
        for (at, word) in words.iter().enumerate() {
            let names_a_table =
                at > 0 && ["FROM", "JOIN", "UPDATE", "INTO"].contains(&words[at - 1]);
            assert!(
                !(names_a_table && THE_OLD_TABLES.contains(word)),
                "{name} reads {word}"
            );
        }
    }
}

#[tokio::test]
async fn the_books_of_the_merchants_count_the_old_payouts_as_before() {
    let mut kept = kept().await;

    let mut before = rows!(kept.as_before, PAYMENT_BOOKS, moved_money(), GIVEN_UP_AFTER);
    let mut now = rows!(
        kept.as_now,
        persistence::PAYMENT_BOOKS,
        moved_money(),
        GIVEN_UP_AFTER
    );
    before.sort();
    now.sort();

    the_same("PAYMENT_BOOKS", &before, &now);
    assert_eq!(before.len(), kept.merchants.len());
    let said = before.join("\n");
    for seen in [
        "\"out_of_step\": 2",
        "\"out_of_step\": 0",
        "\"tried_payouts\": 9700",
        "\"returned_payouts\": 9700",
    ] {
        assert!(said.contains(seen), "{seen}: {said}");
    }
}

#[tokio::test]
async fn the_payments_and_the_payouts_are_listed_as_before() {
    let mut kept = kept().await;
    let last = *kept.payments.last().unwrap();

    for (after, limit) in [
        (None, 1_000_i64),
        (Some(kept.payments[3]), 4),
        (Some(last), 4),
    ] {
        the_same(
            "PAID_AND_NOT_PAID_OUT",
            &without_the_last_payout(rows!(kept.as_before, PAID_AND_NOT_PAID_OUT, after, limit)),
            &without_what_is_named_since(rows!(
                kept.as_now,
                persistence::PAID_AND_NOT_PAID_OUT,
                after,
                limit
            )),
        );
    }
    let mut listed = 0;
    let mut payouts = 0;
    for merchant in kept.merchants.clone() {
        for (status, before, limit) in [
            (None, None, 1_000_i64),
            (Some("PAID"), None, 1_000),
            (Some("SETTLED"), Some(last), 2),
        ] {
            let as_before = rows!(
                kept.as_before,
                RECEIVED_BY_A_MERCHANT,
                merchant,
                None::<time::OffsetDateTime>,
                None::<time::OffsetDateTime>,
                status,
                None::<&str>,
                None::<uuid::Uuid>,
                before,
                limit
            );
            listed += as_before.len();
            the_same(
                "RECEIVED_BY_A_MERCHANT",
                &without_the_last_payout(as_before),
                &without_what_is_named_since(rows!(
                    kept.as_now,
                    persistence::RECEIVED_BY_A_MERCHANT,
                    merchant,
                    None::<time::OffsetDateTime>,
                    None::<time::OffsetDateTime>,
                    status,
                    None::<&str>,
                    None::<uuid::Uuid>,
                    before,
                    limit
                )),
            );
        }
        for (before, limit) in [(None, 1_000_i64), (Some(8_i64), 2)] {
            let as_before = rows!(
                kept.as_before,
                OLD_PAYOUTS_OF_A_MERCHANT,
                merchant,
                None::<time::OffsetDateTime>,
                None::<time::OffsetDateTime>,
                before,
                limit
            );
            payouts += as_before.len();
            the_same(
                "OLD_PAYOUTS_OF_A_MERCHANT",
                &without(&["bank_silent_since_close"], as_before),
                &rows!(
                    kept.as_now,
                    persistence::OLD_PAYOUTS_OF_A_MERCHANT,
                    merchant,
                    None::<time::OffsetDateTime>,
                    None::<time::OffsetDateTime>,
                    before,
                    limit
                ),
            );
        }
    }
    assert!(listed > kept.payments.len(), "{listed}");
    assert!(payouts > 22, "{payouts}");
    let mut of_a_status = 0;
    for status in PayoutStatus::ALL {
        for (before, limit) in [(None, 1_000_i64), (Some(12_i64), 3)] {
            let as_before = rows!(
                kept.as_before,
                OLD_PAYOUTS_OF_A_STATUS,
                status.as_str(),
                before,
                limit
            );
            of_a_status += as_before.len();
            the_same(
                "OLD_PAYOUTS_OF_A_STATUS",
                &as_before,
                &rows!(
                    kept.as_now,
                    persistence::OLD_PAYOUTS_OF_A_STATUS,
                    status.as_str(),
                    before,
                    limit
                ),
            );
        }
        for outcome in [None, Some("OPEN"), Some("MOVED"), Some("REFUSED")] {
            the_same(
                "PAYOUTS_SELECTED",
                &rows!(kept.as_before, PAYOUTS_SELECTED, status.as_str(), outcome),
                &rows!(
                    kept.as_now,
                    persistence::PAYOUTS_SELECTED,
                    status.as_str(),
                    outcome
                ),
            );
        }
    }
    assert!(of_a_status > 22, "{of_a_status}");
}

#[tokio::test]
async fn the_check_against_the_ledger_sees_the_old_payouts_as_before() {
    let mut kept = kept().await;

    let before = rows!(
        kept.as_before,
        A_PAGE_OF_PAYMENTS,
        0_i64,
        i64::MAX,
        1_000_i64,
        moved_money()
    );
    the_same(
        "A_PAGE",
        &before,
        &rows!(
            kept.as_now,
            payment_reads::A_PAGE,
            0_i64,
            i64::MAX,
            1_000_i64,
            moved_money()
        ),
    );
    assert_eq!(before.len(), kept.payments.len());
    let said = before.join("\n");
    for seen in [
        "\"payout_attempted\": true",
        "\"payout_attempted\": false",
        "\"payout_paid\": true",
        "\"payout_paid\": false",
    ] {
        assert!(said.contains(seen), "{seen}");
    }
    let mut these_before = rows!(
        kept.as_before,
        THESE_PAYMENTS,
        kept.payments.clone(),
        moved_money()
    );
    let mut these_now = rows!(
        kept.as_now,
        payment_reads::THESE,
        kept.payments.clone(),
        moved_money()
    );
    these_before.sort();
    these_now.sort();
    the_same("THESE", &these_before, &these_now);
    assert_eq!(these_before.len(), kept.payments.len());
}

#[tokio::test]
async fn a_refund_reads_whether_a_payout_was_tried_as_before() {
    let mut kept = kept().await;
    let (mut proved, mut quoted, mut discarded) = (0, 0, 0);

    for payment in kept.payments.clone() {
        let before = rows!(kept.as_before, WHAT_PROVES_THE_QUOTE, payment);
        proved += usize::from(before[0].contains("true"));
        the_same(
            "WHAT_PROVES_THE_QUOTE",
            &before,
            &rows!(kept.as_now, persistence::WHAT_PROVES_THE_QUOTE, payment),
        );
        let before = changed!(
            kept.as_before,
            QUOTE_OF_A_PAYMENT_THAT_WAS_PAID_OUT,
            payment
        );
        quoted += before;
        assert_eq!(
            before,
            changed!(
                kept.as_now,
                persistence::QUOTE_OF_A_PAYMENT_THAT_WAS_PAID_OUT,
                payment
            ),
            "{payment}"
        );
        for by_refund in [false, true] {
            for posted in [true, false] {
                let mut undone = kept.as_before.begin().await.unwrap();
                if !posted {
                    sqlx::query("UPDATE payment SET payout_posted_at = NULL WHERE payment_id = $1")
                        .bind(payment)
                        .execute(&mut *undone)
                        .await
                        .unwrap();
                }
                let before = sqlx::query(DISCARD_THE_QUOTE_OF_NO_BATCH)
                    .bind(payment)
                    .bind(by_refund)
                    .execute(&mut *undone)
                    .await
                    .unwrap()
                    .rows_affected();
                undone.rollback().await.unwrap();
                let mut undone = kept.as_now.begin().await.unwrap();
                if !posted {
                    sqlx::query("UPDATE payment SET payout_posted_at = NULL WHERE payment_id = $1")
                        .bind(payment)
                        .execute(&mut *undone)
                        .await
                        .unwrap();
                }
                let now = sqlx::query(persistence::DISCARD_THE_QUOTE_OF_NO_BATCH)
                    .bind(payment)
                    .bind(by_refund)
                    .execute(&mut *undone)
                    .await
                    .unwrap()
                    .rows_affected();
                undone.rollback().await.unwrap();
                discarded += before;
                assert_eq!(before, now, "{payment} {by_refund} {posted}");
            }
        }
    }
    assert!(proved > 0 && proved < kept.payments.len(), "{proved}");
    assert!(discarded > 0, "{discarded}");
    assert!(quoted > 0, "{quoted}");
}
