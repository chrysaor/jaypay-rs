mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;
use support::{Money, Postgres, new_member, new_request_id};

async fn wallet_of(money: &Money, balance: i64) -> String {
    let member = new_member();
    money
        .applied("/money/increase", &new_request_id(), &member, balance)
        .await;
    member
}

async fn paid(money: &Money, payment_id: i64, merchant: &str, price: i64, fee: i64) {
    let payer = wallet_of(money, price).await;
    money
        .pay(
            &format!("payment-{payment_id}-decrease"),
            &payer,
            merchant,
            price,
            &fee.to_string(),
        )
        .await;
}

async fn paid_out(money: &Money, payment_id: i64, merchant: &str, amount: i64, fee: i64) {
    let (status, body) = money
        .post_json(
            "/ledger/payouts",
            &json!({
                "paymentId": payment_id.to_string(),
                "debitRequestId": format!("payment-{payment_id}-decrease"),
                "merchantId": merchant,
                "amount": amount,
                "fee": fee,
            })
            .to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn confirmed(money: &Money, payment_id: i64) {
    let (status, body) = money
        .post_json(
            "/ledger/payouts/confirm",
            &json!({ "paymentId": payment_id.to_string() }).to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn ledgers(money: &Money, query: &str) -> Value {
    let (status, body) = money.get(&format!("/ledger/merchants{query}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn merchant(id: &str, payables: i64, open: i64, confirmed: i64) -> Value {
    json!({
        "merchantId": id,
        "payables": payables,
        "openPayouts": open,
        "confirmedPayouts": confirmed,
        "refunds": 0,
        "receivable": 0,
    })
}

#[tokio::test]
async fn answers_for_each_merchant_its_payables_its_open_payouts_and_its_confirmed_payouts() {
    let money = Money::start().await;
    let first = "100000000001";
    let second = "100000000002";
    paid(&money, 11, first, 1000, 30).await;
    paid(&money, 12, first, 2000, 60).await;
    paid(&money, 13, first, 4000, 120).await;
    paid(&money, 14, second, 500, 0).await;
    paid_out(&money, 11, first, 970, 30).await;
    paid_out(&money, 12, first, 1940, 60).await;
    confirmed(&money, 11).await;

    assert_eq!(
        ledgers(&money, "").await,
        json!({
            "feeRevenue": 210,
            "merchants": [merchant(first, 3880, 1940, 970), merchant(second, 500, 0, 0)],
            "nextAfter": null,
        })
    );
}

#[tokio::test]
async fn counts_only_the_payments_up_to_the_one_named() {
    let money = Money::start().await;
    let first = "100000000001";
    paid(&money, 21, first, 1000, 30).await;
    paid(&money, 22, first, 2000, 60).await;
    paid_out(&money, 21, first, 970, 30).await;
    paid_out(&money, 22, first, 1940, 60).await;
    confirmed(&money, 22).await;

    assert_eq!(
        ledgers(&money, "?upTo=21").await,
        json!({
            "feeRevenue": 30,
            "merchants": [merchant(first, 0, 970, 0)],
            "nextAfter": null,
        })
    );
    assert_eq!(
        ledgers(&money, "?upTo=20").await,
        json!({ "feeRevenue": 0, "merchants": [], "nextAfter": null })
    );
}

#[tokio::test]
async fn a_debit_that_names_a_merchant_and_no_payment_counts_whatever_upto_says() {
    let money = Money::start().await;
    let first = "100000000001";
    let payer = wallet_of(&money, 700).await;
    money.pay(&new_request_id(), &payer, first, 700, "7").await;

    assert_eq!(
        ledgers(&money, "?upTo=1").await,
        json!({
            "feeRevenue": 7,
            "merchants": [merchant(first, 693, 0, 0)],
            "nextAfter": null,
        })
    );
}

#[tokio::test]
async fn pages_through_the_merchants_by_their_number() {
    let money = Money::start().await;
    let merchants = ["100000000001", "100000000002", "100000000003"];
    for (payment_id, merchant) in (31..).zip(merchants) {
        paid(&money, payment_id, merchant, 100, 0).await;
    }

    let first = ledgers(&money, "?size=2").await;
    assert_eq!(
        first["merchants"],
        json!([
            merchant(merchants[0], 100, 0, 0),
            merchant(merchants[1], 100, 0, 0)
        ])
    );
    assert_eq!(first["nextAfter"], merchants[1]);
    let second = ledgers(&money, &format!("?size=2&after={}", merchants[1])).await;
    assert_eq!(
        second["merchants"],
        json!([merchant(merchants[2], 100, 0, 0)])
    );
    assert_eq!(second["nextAfter"], Value::Null);
}

#[tokio::test]
async fn refuses_a_page_or_a_payment_it_cannot_read() {
    let money = Money::start().await;
    for (query, error) in [
        ("?size=0", "INVALID_PAGE"),
        ("?size=1001", "INVALID_PAGE"),
        ("?size=a", "INVALID_PAGE"),
        ("?size=1&size=2", "INVALID_PAGE"),
        ("?after=abc", "INVALID_PAGE"),
        ("?upTo=-1", "INVALID_PAYMENT_ID"),
        ("?upTo=1&upTo=2", "INVALID_PAYMENT_ID"),
        ("?upTo=x", "INVALID_PAYMENT_ID"),
    ] {
        let (status, body) = money.get(&format!("/ledger/merchants{query}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query} {body}");
        assert_eq!(body["error"], error, "{query} {body}");
    }
}

#[tokio::test]
async fn answers_for_many_payouts_with_a_plan_made_for_no_payment_in_particular() {
    const PAYOUTS: i64 = 20_000;
    let postgres = Postgres::start().await;
    sqlx::raw_sql(
        "DO $$ BEGIN EXECUTE format('ALTER DATABASE %I SET plan_cache_mode = force_generic_plan', current_database()); END $$",
    )
    .execute(postgres.owner().await.pool())
    .await
    .unwrap();
    let money = Money::start_on(postgres).await;
    let first = "100000000001";
    let mut ledger = money.owner.pool().acquire().await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!(
        "ALTER TABLE ledger_entry SET (autovacuum_enabled = false);
         ALTER TABLE ledger_line SET (autovacuum_enabled = false);
         INSERT INTO ledger_entry (entry_key, recorded_at)
             SELECT 'payment-' || id || '-decrease', now() FROM generate_series(1, {PAYOUTS}) AS id;
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount)
             SELECT 'payment-' || id || '-decrease', account, owner, amount
             FROM generate_series(1, {PAYOUTS}) AS id, (VALUES
                 ('MERCHANT_PAYABLES', '{first}', -1000), ('BANK', '', 1000)) AS of (account, owner, amount);
         ANALYZE;
         INSERT INTO ledger_entry (entry_key, recorded_at)
             SELECT 'payout:' || id, now() FROM generate_series(1, {PAYOUTS}) AS id
             UNION ALL SELECT 'confirmed:payout:' || id, now() FROM generate_series(2, {PAYOUTS}, 2) AS id;
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount)
             SELECT 'payout:' || id, 'MERCHANT_PAYABLES', '{first}', 970 FROM generate_series(1, {PAYOUTS}) AS id
             UNION ALL SELECT 'payout:' || id, 'BANK_TRANSFER_CLEARING', 'payout:' || id, -970
                 FROM generate_series(1, {PAYOUTS}) AS id
             UNION ALL SELECT 'confirmed:payout:' || id, 'BANK_TRANSFER_CLEARING', 'payout:' || id, 970
                 FROM generate_series(2, {PAYOUTS}, 2) AS id
             UNION ALL SELECT 'confirmed:payout:' || id, 'BANK', '', -970
                 FROM generate_series(2, {PAYOUTS}, 2) AS id"
    )))
    .execute(&mut *ledger)
    .await
    .unwrap();

    let answered = tokio::time::timeout(Duration::from_secs(10), ledgers(&money, "?upTo=20000"))
        .await
        .expect("the ledgers of the merchants are read within the limit of a statement");

    assert_eq!(
        answered["merchants"],
        json!([merchant(
            first,
            30 * PAYOUTS,
            970 * PAYOUTS / 2,
            970 * PAYOUTS / 2,
        )])
    );
}

#[tokio::test]
async fn an_entry_keeps_the_number_it_is_counted_up_to() {
    let money = Money::start().await;
    let keys = [
        ("payment-21-decrease", Some(21)),
        ("payout:22", Some(22)),
        ("confirmed:payout:23", Some(23)),
        ("opening:payment:24", Some(24)),
        ("refund:25", Some(25)),
        ("refund:26:2", Some(26)),
        ("payment-27-decrease-void", None),
        ("remittance-28-decrease", None),
        ("top-up-29", None),
    ];
    for (key, _) in keys {
        sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
            .bind(key)
            .execute(money.owner.pool())
            .await
            .unwrap();
    }

    let kept: Vec<(String, Option<i64>)> = sqlx::query_as(
        "SELECT entry_key, counted_up_to FROM ledger_entry WHERE entry_key = ANY($1)",
    )
    .bind(keys.map(|(key, _)| key.to_owned()).to_vec())
    .fetch_all(money.database.pool())
    .await
    .unwrap();

    for (key, counted_up_to) in keys {
        assert!(
            kept.contains(&(key.to_owned(), counted_up_to)),
            "{key}: {kept:?}"
        );
    }
    assert_eq!(kept.len(), keys.len());
}
