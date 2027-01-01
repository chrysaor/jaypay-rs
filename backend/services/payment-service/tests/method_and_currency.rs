mod support;

use payment_service::adapter::{payment_reads, refund_reads};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Connection, PgPool};

use support::{Payment, Postgres, id, old_payouts as old, payment, request_id};

const INSERT_OF_0_23_0: &str = "\
INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
  fee_rate_basis_points, fee, payout, payment_status, requested_at, public_id, order_id) \
VALUES ($1, $2, $3, $4, $5, $6, $7, 'REQUESTED', now(), $8, \
  (SELECT checkout_session.order_id FROM checkout_session \
   WHERE checkout_session.session_id = $1 AND checkout_session.merchant_id = $3 \
   AND checkout_session.amount = $4)) \
ON CONFLICT DO NOTHING";
const SELECT_OF_0_23_0: &str = "\
SELECT payment_id, public_id, request_id, request_membership_id, franchise_id, request_price, fee_rate_basis_points, \
  fee, payout, payment_status, requested_at, approved_at, sweep_attempts, refunded_amount, \
  refunded_fee, refund_count, payout_owed, payout_offset, payout_quote, payout_fee, order_id \
FROM payment WHERE request_id = $1";
const METHOD_AND_CURRENCY: &str =
    "SELECT payment_method, currency FROM payment WHERE request_id = $1";
const LAST_MIGRATION_BEFORE: i64 = 85;
const ADDED: &str = include_str!("../migrations/0087_payment_method_and_currency.sql");
const CHECKED: &str =
    include_str!("../migrations/0088_payment_method_and_currency_are_checked.sql");
const RULES: [(&str, &str); 2] = [
    ("payment_method", "payment_method_is_known"),
    ("currency", "payment_currency_is_known"),
];
const LOCKS_HELD_ON_PAYMENT: &str = "\
SELECT mode FROM pg_locks WHERE pid = pg_backend_pid() AND relation = 'payment'::regclass ORDER BY mode";
const FILE_OF_PAYMENT: &str = "SELECT pg_relation_filenode('payment')::bigint";

async fn stored_by_0_23_0(pool: &PgPool, request_id: &str, payer: &str, merchant: &str) {
    let stored = sqlx::query(INSERT_OF_0_23_0)
        .bind(request_id)
        .bind(payer.parse::<i64>().unwrap())
        .bind(merchant.parse::<i64>().unwrap())
        .bind(3_000_i64)
        .bind(300)
        .bind(90_i64)
        .bind(2_910_i64)
        .bind(uuid::Uuid::now_v7())
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(stored.rows_affected(), 1);
}

async fn method_and_currency(pool: &PgPool, request_id: &str) -> (String, String) {
    sqlx::query_as(METHOD_AND_CURRENCY)
        .bind(request_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn written_by_a_later_release(pool: &PgPool, payment_id: i64, column: &str, value: &str) {
    let (_, rule) = RULES.into_iter().find(|(of, _)| *of == column).unwrap();
    for statement in [
        format!("ALTER TABLE payment DROP CONSTRAINT {rule}"),
        format!("UPDATE payment SET {column} = '{value}' WHERE payment_id = {payment_id}"),
    ] {
        sqlx::raw_sql(AssertSqlSafe(statement))
            .execute(pool)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_payment_that_0_23_0_stores_is_a_wallet_payment_in_krw_and_this_release_finishes_it() {
    let service = Payment::start().await;
    let pool = service.database.pool();
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.merchant().await;
    let request_id = request_id();

    stored_by_0_23_0(pool, &request_id, &payer, &merchant).await;

    assert_eq!(
        method_and_currency(pool, &request_id).await,
        ("WALLET".to_owned(), "KRW".to_owned())
    );
    let (status, paid) = service
        .post(&payment(&request_id, &payer, &merchant, "3000"))
        .await;
    assert_eq!(status, StatusCode::OK, "{paid}");
    assert_eq!(paid["paymentStatus"], "PAID");
    assert_eq!(service.jaypay.balance(&payer), 7_000);
}

#[tokio::test]
async fn a_payment_of_this_release_is_stored_with_its_method_and_currency_and_0_23_0_reads_it() {
    let service = Payment::start().await;
    let pool = service.database.pool();
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.merchant().await;
    let request_id = request_id();
    sqlx::raw_sql(
        "ALTER TABLE payment ALTER COLUMN payment_method DROP DEFAULT, ALTER COLUMN currency DROP DEFAULT",
    )
    .execute(pool)
    .await
    .unwrap();

    let paid = service
        .pay(&payment(&request_id, &payer, &merchant, "3000"))
        .await;

    assert_eq!(
        method_and_currency(pool, &request_id).await,
        ("WALLET".to_owned(), "KRW".to_owned())
    );
    let read = sqlx::query(SELECT_OF_0_23_0)
        .bind(&request_id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(sqlx::Row::get::<i64, _>(&read, "payment_id"), id(&paid));
}

#[tokio::test]
async fn the_database_refuses_a_method_or_a_currency_that_is_missing_or_not_known() {
    let service = Payment::start().await;
    let pool = service.database.pool();
    let merchant = service.merchant().await;
    let paid = service.paid(&merchant, 970).await;

    for (column, rule) in RULES {
        for (value, refused_by) in [
            ("NULL", column),
            ("''", rule),
            ("'CARD'", rule),
            ("'JPY'", rule),
            ("'krw'", rule),
            ("'wallet'", rule),
        ] {
            let refused = sqlx::raw_sql(AssertSqlSafe(format!(
                "UPDATE payment SET {column} = {value} WHERE payment_id = {paid}"
            )))
            .execute(pool)
            .await
            .unwrap_err()
            .to_string();
            assert!(refused.contains(refused_by), "{column} {value}: {refused}");
        }
        let validated: bool = sqlx::query_scalar(
            "SELECT convalidated FROM pg_constraint \
             WHERE conrelid = 'payment'::regclass AND conname = $1",
        )
        .bind(rule)
        .fetch_one(pool)
        .await
        .unwrap();
        assert!(validated, "{rule}");
    }
}

#[tokio::test]
async fn a_payment_by_a_method_or_in_a_currency_this_build_does_not_know_is_not_read_as_another() {
    for (column, value) in [("payment_method", "CARD"), ("currency", "JPY")] {
        let service = Payment::start().await;
        let pool = service.database.pool();
        let payer = service.jaypay.member_with_balance(10_000);
        let merchant = service.merchant().await;
        let request_id = request_id();
        stored_by_0_23_0(pool, &request_id, &payer, &merchant).await;
        let payment_id: i64 =
            sqlx::query_scalar("SELECT payment_id FROM payment WHERE request_id = $1")
                .bind(&request_id)
                .fetch_one(pool)
                .await
                .unwrap();
        written_by_a_later_release(pool, payment_id, column, value).await;

        let (status, answer) = service
            .post(&payment(&request_id, &payer, &merchant, "3000"))
            .await;
        let (history, _) = service.get(&format!("/payment/history/{payer}")).await;

        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{column} {answer}"
        );
        assert_eq!(history, StatusCode::INTERNAL_SERVER_ERROR, "{column}");
        assert!(service.jaypay.money_calls().is_empty(), "{column}");
        assert_eq!(service.status_of(payment_id).await, "REQUESTED", "{column}");
        let read = payment_reads::read_these(pool, &[payment_id])
            .await
            .unwrap()
            .remove(&payment_id)
            .unwrap();
        let unreadable = read.unwrap_err().to_string();
        assert!(
            unreadable.contains(&payment_id.to_string()) && unreadable.contains(value),
            "{unreadable}"
        );
    }
}

#[tokio::test]
async fn a_refund_of_a_payment_in_a_currency_this_build_does_not_know_is_not_read_as_krw() {
    let service = Payment::start().await;
    let pool = service.database.pool();
    let merchant = service.merchant().await;
    let paid = service.paid(&merchant, 970).await;
    let refund: i64 = sqlx::query_scalar(
        "INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
           merchant_share, reason, requester_kind, requester, refund_status, after_payout, requested_at, public_id) \
         SELECT payment_id, franchise_id, request_membership_id, 'once', 100, 3, 97, 'REQUESTED_BY_CUSTOMER', \
           'MERCHANT_KEY', 'key', 'REQUESTED', false, now(), gen_random_uuid() FROM payment WHERE payment_id = $1 \
         RETURNING refund_id",
    )
    .bind(paid)
    .fetch_one(pool)
    .await
    .unwrap();
    written_by_a_later_release(pool, paid, "currency", "JPY").await;

    let read = refund_reads::read_these_refunds(pool, &[refund])
        .await
        .unwrap();

    let unreadable = read.into_values().next().unwrap().unwrap_err().to_string();
    assert!(unreadable.contains("JPY"), "{unreadable}");
}

#[tokio::test]
async fn a_refund_told_in_another_currency_is_not_concluded() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let paid = service.paid(&merchant, 970).await;
    service
        .jaypay
        .with(|ledger| ledger.refunds_told_in = Some(json!("JPY")));
    let asked = service
        .client()
        .post(format!("{}/payments/{paid}/refunds", service.service))
        .header("x-jaypay-staff", "admin-kim")
        .header("Idempotency-Key", request_id())
        .json(&json!({"amount": 100, "reason": "REQUESTED_BY_CUSTOMER", "memo": "asked by phone"}));

    let (status, answer) = service.send(asked).await;

    let kept: Vec<(String, bool)> = sqlx::query_as(
        "SELECT refund_status, ledger_defect_at IS NOT NULL FROM refund WHERE payment_id = $1",
    )
    .bind(paid)
    .fetch_all(service.database.pool())
    .await
    .unwrap();
    assert_eq!(kept, [("REQUESTED".to_owned(), true)], "{status} {answer}");
}

#[tokio::test]
async fn a_debit_told_in_another_currency_does_not_conclude_the_payment() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    for (balance, told, concludes_as) in [
        (10_000, json!("JPY"), None),
        (0, json!("JPY"), None),
        (10_000, json!("krw"), None),
        (10_000, json!(410), None),
        (10_000, json!("KRW"), Some("PAID")),
        (0, json!("KRW"), Some("FAILED")),
        (10_000, Value::Null, Some("PAID")),
    ] {
        let payer = service.jaypay.member_with_balance(balance);
        let request_id = request_id();
        let body = payment(&request_id, &payer, &merchant, "3000");
        service
            .jaypay
            .with(|ledger| ledger.debits_told_in = Some(told.clone()));

        let (status, answer) = service.post(&body).await;

        let Some(concluded) = concludes_as else {
            assert_eq!(
                status,
                StatusCode::SERVICE_UNAVAILABLE,
                "{told} {balance} {answer}"
            );
            service.jaypay.with(|ledger| ledger.debits_told_in = None);
            let (status, answer) = service.post(&body).await;
            assert_eq!(status, StatusCode::OK, "{told} {balance} {answer}");
            let after = if balance == 0 { "FAILED" } else { "PAID" };
            assert_eq!(answer["paymentStatus"], after, "{told} {balance}");
            continue;
        };
        assert_eq!(status, StatusCode::OK, "{told} {balance} {answer}");
        assert_eq!(answer["paymentStatus"], concluded, "{told} {balance}");
    }
}

#[tokio::test]
async fn a_voided_debit_told_in_another_currency_does_not_conclude_the_payment() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    for applied in [false, true] {
        let payer = service.jaypay.member_with_balance(10_000);
        let request_id = request_id();
        let body = payment(&request_id, &payer, &merchant, "3000");
        service.jaypay.with(|ledger| {
            ledger.debits_told_in = Some(json!("JPY"));
            if applied {
                ledger
                    .debits_applied_then_not_postable
                    .insert(payer.clone());
            } else {
                ledger.debits_not_postable.insert(payer.clone());
            }
        });

        let (status, answer) = service.post(&body).await;

        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "{applied} {answer}"
        );
        assert_eq!(service.jaypay.with(|ledger| ledger.void_calls.len()), 1);
        service.jaypay.with(|ledger| {
            ledger.debits_told_in = None;
            ledger.void_calls.clear();
        });
        let (status, answer) = service.post(&body).await;
        assert_eq!(status, StatusCode::OK, "{applied} {answer}");
        let after = if applied { "PAID" } else { "FAILED" };
        assert_eq!(answer["paymentStatus"], after);
    }
}

#[tokio::test]
async fn the_columns_come_without_writing_the_table_again_and_are_checked_beside_writers() {
    let postgres = Postgres::start().await;
    let mut connection = old::migrated_to(&postgres, LAST_MIGRATION_BEFORE).await;
    for merchant in 41..=45 {
        old::payment(&mut connection, merchant, "PAID", old::Payout::NotStarted).await;
    }
    let file: i64 = sqlx::query_scalar(FILE_OF_PAYMENT)
        .fetch_one(&mut connection)
        .await
        .unwrap();

    sqlx::raw_sql(AssertSqlSafe(format!("BEGIN; {ADDED} COMMIT")))
        .execute(&mut connection)
        .await
        .unwrap();
    let mut checking = connection.begin().await.unwrap();
    sqlx::raw_sql(CHECKED)
        .execute(&mut *checking)
        .await
        .unwrap();
    let locks: Vec<String> = sqlx::query_scalar(LOCKS_HELD_ON_PAYMENT)
        .fetch_all(&mut *checking)
        .await
        .unwrap();
    checking.commit().await.unwrap();

    assert!(
        locks
            .iter()
            .all(|lock| ["AccessShareLock", "ShareUpdateExclusiveLock"].contains(&lock.as_str())),
        "{locks:?}"
    );
    assert!(
        locks.contains(&"ShareUpdateExclusiveLock".to_owned()),
        "{locks:?}"
    );
    let after: i64 = sqlx::query_scalar(FILE_OF_PAYMENT)
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(file, after);
    let of_the_earlier_payments: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM payment WHERE payment_method = 'WALLET' AND currency = 'KRW'",
    )
    .fetch_one(&mut connection)
    .await
    .unwrap();
    assert_eq!(of_the_earlier_payments, 5);
}
