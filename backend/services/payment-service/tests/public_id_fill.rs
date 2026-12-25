mod support;

use jaypay_common::metrics::Metrics;
use jaypay_id::{PaymentPublicId, PayoutPublicId, RefundPublicId};
use payment_service::adapter::{metrics::PublicIdGauges, persistence::PublicIdFill};
use reqwest::StatusCode;
use serde_json::Value;
use support::Payment;
use uuid::Uuid;

const TABLES: [(&str, &str); 3] = [
    ("payment", "payment_id"),
    ("refund", "refund_id"),
    ("payout", "payout_id"),
];

async fn payments_of_the_release_before(service: &Payment, payer: &str, merchant: &str, rows: i32) {
    sqlx::query(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at) \
         SELECT 'old-' || gen_random_uuid(), $1, $2, 1000, 300, 30, 970, 'PAID', now(), now() \
         FROM generate_series(1, $3) AS number",
    )
    .bind(payer.parse::<i64>().unwrap())
    .bind(merchant.parse::<i64>().unwrap())
    .bind(rows)
    .execute(service.database.pool())
    .await
    .unwrap();
}

async fn rows_of_the_release_before(service: &Payment, payer: &str, merchant: &str, rows: i32) {
    payments_of_the_release_before(service, payer, merchant, rows).await;
    sqlx::query(
        "INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
         merchant_share, reason, requester_kind, requester, refund_status, requested_at, concluded_at) \
         SELECT payment_id, franchise_id, request_membership_id, 'old-' || payment_id, 100, 3, 97, \
                'DUPLICATE', 'STAFF', 'manager-kim', 'SUCCEEDED', now(), now() FROM payment",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
    sqlx::query(
        "WITH old AS (INSERT INTO payout (request_id, merchant_id, amount, bank_name, \
                      bank_account_number, payout_status, requested_at, answered_at) \
                      SELECT 'settlement-' || payment_id, franchise_id, 970, 'jaybank', '100-1', \
                             'PAID', now(), now() FROM payment RETURNING payout_id, request_id) \
         INSERT INTO payout_payment (payout_id, payment_id, attempt) \
         SELECT payout_id, replace(request_id, 'settlement-', '')::bigint, 1 FROM old",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
}

async fn public_ids(service: &Payment, table: &str, key: &str) -> Vec<(i64, Option<Uuid>)> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {key}, public_id FROM {table} ORDER BY {key}"
    )))
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

fn fill(service: &Payment, metrics: &Metrics, batch: i64) -> PublicIdFill {
    PublicIdFill::new(
        service.database.clone(),
        PublicIdGauges::new(metrics),
        batch,
    )
}

fn missing(metrics: &Metrics, table: &str) -> Option<i64> {
    let series = format!("jaypay_payment_public_ids_missing{{table=\"{table}\"}} ");
    metrics
        .encode()
        .lines()
        .find_map(|line| line.strip_prefix(&series)?.parse().ok())
}

async fn read(service: &Payment, path: &str) -> Value {
    let (status, answer) = service.get(path).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_without_a_public_id_get_one_and_the_answers_carry_it() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    rows_of_the_release_before(&service, &payer, &merchant, 2).await;
    let mut fill = fill(&service, &Metrics::default(), 100);

    let filled = fill.step().await.unwrap();

    assert_eq!(filled, 6);
    for (table, key) in TABLES {
        for (id, public_id) in public_ids(&service, table, key).await {
            let public_id = public_id.unwrap_or_else(|| panic!("{table} {id} has no public id"));
            assert_eq!(public_id.get_version_num(), 7, "{table} {id}");
        }
    }
    let history = read(&service, &format!("/payment/history/{payer}")).await;
    let payouts = read(&service, "/settlement/payouts?status=PAID").await;
    let refunds = read(&service, "/settlement/refunds?status=SUCCEEDED").await;
    for payment in history["payments"].as_array().unwrap() {
        let public_id: PaymentPublicId = payment["publicId"].as_str().unwrap().parse().unwrap();
        assert!(public_id.to_string().starts_with("pay_"), "{payment}");
    }
    for payout in payouts["payouts"].as_array().unwrap() {
        let public_id: PayoutPublicId = payout["publicId"].as_str().unwrap().parse().unwrap();
        assert!(public_id.to_string().starts_with("po_"), "{payout}");
    }
    let refunds = refunds["refunds"].as_array().unwrap();
    assert_eq!(refunds.len(), 2, "{refunds:?}");
    for refund in refunds {
        let public_id: RefundPublicId = refund["publicId"].as_str().unwrap().parse().unwrap();
        assert!(public_id.to_string().starts_with("rfd_"), "{refund}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_with_a_public_id_keeps_it_however_often_the_fill_runs() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    rows_of_the_release_before(&service, &payer, &merchant, 3).await;
    let mut fill = fill(&service, &Metrics::default(), 100);
    fill.step().await.unwrap();
    let mut first = Vec::new();
    for (table, key) in TABLES {
        first.push(public_ids(&service, table, key).await);
    }

    let mut filled_again = 0;
    for _ in 0..3 {
        filled_again += fill.step().await.unwrap();
    }

    assert_eq!(filled_again, 0);
    for ((table, key), first) in TABLES.into_iter().zip(first) {
        assert!(
            first.iter().all(|(_, public_id)| public_id.is_some()),
            "{table}"
        );
        assert_eq!(public_ids(&service, table, key).await, first, "{table}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn more_rows_than_a_batch_are_filled_over_several_runs_and_counted_once_the_pass_ends() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    rows_of_the_release_before(&service, &payer, &merchant, 7).await;
    let metrics = Metrics::default();
    let mut fill = fill(&service, &metrics, 3);
    assert_eq!(missing(&metrics, "payment"), None);

    let first = fill.step().await.unwrap();

    assert_eq!(first, 9);
    for (table, _) in TABLES {
        assert_eq!(missing(&metrics, table), None, "{table}");
    }
    let mut filled = first;
    for _ in 0..2 {
        filled += fill.step().await.unwrap();
    }
    assert_eq!(filled, 21);
    for (table, key) in TABLES {
        assert_eq!(missing(&metrics, table), Some(0), "{table}");
        let rows = public_ids(&service, table, key).await;
        assert_eq!(rows.len(), 7, "{table}");
        assert!(
            rows.iter().all(|(_, public_id)| public_id.is_some()),
            "{table}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_the_release_before_writes_after_a_pass_are_counted_and_filled_by_the_next() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    let metrics = Metrics::default();
    let mut fill = fill(&service, &metrics, 100);
    fill.step().await.unwrap();
    assert_eq!(missing(&metrics, "payment"), Some(0));
    rows_of_the_release_before(&service, &payer, &merchant, 4).await;

    let filled = fill.step().await.unwrap();

    assert_eq!(filled, 12);
    for (table, key) in TABLES {
        assert_eq!(missing(&metrics, table), Some(0), "{table}");
        let rows = public_ids(&service, table, key).await;
        assert!(
            rows.iter().all(|(_, public_id)| public_id.is_some()),
            "{table}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_at_once_write_each_public_id_once() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    rows_of_the_release_before(&service, &payer, &merchant, 200).await;
    let instances: Vec<_> = (0..2)
        .map(|_| {
            let mut fill = fill(&service, &Metrics::default(), 7);
            tokio::spawn(async move {
                let mut filled = 0;
                for _ in 0..40 {
                    filled += fill.step().await.unwrap();
                }
                filled
            })
        })
        .collect();

    let mut filled = 0;
    for instance in instances {
        filled += instance.await.unwrap();
    }

    assert_eq!(filled, 600);
    for (table, key) in TABLES {
        let rows = public_ids(&service, table, key).await;
        assert_eq!(rows.len(), 200, "{table}");
        assert!(
            rows.iter().all(|(_, public_id)| public_id.is_some()),
            "{table}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_skipped_while_another_transaction_holds_it_is_filled_by_the_next_pass_however_fast_rows_come()
 {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    payments_of_the_release_before(&service, &payer, &merchant, 4).await;
    let first: i64 = sqlx::query_scalar("SELECT min(payment_id) FROM payment")
        .fetch_one(service.database.pool())
        .await
        .unwrap();
    let mut holder = service.database.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payment WHERE payment_id = $1 FOR UPDATE")
        .bind(first)
        .execute(&mut *holder)
        .await
        .unwrap();
    let metrics = Metrics::default();
    let mut fill = fill(&service, &metrics, 3);
    fill.step().await.unwrap();
    holder.commit().await.unwrap();

    for _ in 0..6 {
        payments_of_the_release_before(&service, &payer, &merchant, 3).await;
        fill.step().await.unwrap();
    }

    let held: Option<Uuid> =
        sqlx::query_scalar("SELECT public_id FROM payment WHERE payment_id = $1")
            .bind(first)
            .fetch_one(service.database.pool())
            .await
            .unwrap();
    assert!(held.is_some(), "payment {first} has no public id");
    assert!(missing(&metrics, "payment").is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_table_the_fill_cannot_read_leaves_the_other_tables_filled() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    rows_of_the_release_before(&service, &payer, &merchant, 2).await;
    sqlx::query("ALTER TABLE payment RENAME TO payment_away")
        .execute(service.database.pool())
        .await
        .unwrap();
    let mut fill = fill(&service, &Metrics::default(), 100);

    let failed = fill.step().await;

    sqlx::query("ALTER TABLE payment_away RENAME TO payment")
        .execute(service.database.pool())
        .await
        .unwrap();
    assert!(failed.is_err());
    for (table, key) in [("refund", "refund_id"), ("payout", "payout_id")] {
        let rows = public_ids(&service, table, key).await;
        assert_eq!(rows.len(), 2, "{table}");
        assert!(
            rows.iter().all(|(_, public_id)| public_id.is_some()),
            "{table}"
        );
    }
}
