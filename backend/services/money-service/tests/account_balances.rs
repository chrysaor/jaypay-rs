mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Money, Postgres, new_member};

const BALANCE_ROWS: i64 = 28;

async fn row(pool: &PgPool, merchant: &str) -> Option<(i64, i64, String)> {
    sqlx::query_as(
        "SELECT booked, reserved, currency FROM account_balance \
         WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
    )
    .bind(merchant)
    .fetch_optional(pool)
    .await
    .unwrap()
}

async fn as_the_release_before_wrote(pool: &PgPool, key: &str, merchant: &str, amount: i64) {
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
        .bind(key)
        .execute(pool)
        .await
        .unwrap();
    for (kind, owner, signed) in [
        ("BANK", "JAYPAY", amount),
        ("MERCHANT_PAYABLES", merchant, -amount),
    ] {
        sqlx::query(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ($1, $2, $3, $4)",
        )
        .bind(key)
        .bind(kind)
        .bind(owner)
        .bind(signed)
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn posted(money: &Money, path: &str, body: Value) -> Value {
    let (status, answer) = money
        .send(
            money
                .client()
                .post(format!("{}{path}", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-service", "payment-service")
                .body(body.to_string()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

#[tokio::test]
async fn what_a_merchant_is_owed_has_a_row_that_follows_each_entry() {
    let money = Money::start().await;
    let payment_id = new_member();
    let debit = format!("payment-{payment_id}-decrease");
    let payer = money.member_with_balance(6000).await;
    let merchant = new_member();

    assert_eq!(row(money.database.pool(), &merchant).await, None);
    money.pay(&debit, &payer, &merchant, 3000, "90").await;
    assert_eq!(
        row(money.database.pool(), &merchant).await,
        Some((2910, 0, "KRW".to_owned()))
    );
    money
        .pay(&format!("{debit}-2"), &payer, &merchant, 1000, "0")
        .await;
    assert_eq!(
        row(money.database.pool(), &merchant).await,
        Some((3910, 0, "KRW".to_owned()))
    );
    money.pay(&debit, &payer, &merchant, 3000, "90").await;
    assert_eq!(
        row(money.database.pool(), &merchant).await,
        Some((3910, 0, "KRW".to_owned()))
    );
    posted(
        &money,
        "/ledger/payouts",
        json!({"paymentId": payment_id, "debitRequestId": debit, "merchantId": merchant, "amount": 2910, "fee": 90}),
    )
    .await;
    assert_eq!(
        row(money.database.pool(), &merchant).await,
        Some((1000, 0, "KRW".to_owned()))
    );

    let reconciliation = money.reconciliation().await;
    assert_eq!(reconciliation["mismatchedAccountBalanceCount"], 0);
    assert_eq!(reconciliation["mismatchedAccountBalances"], json!([]));
}

#[tokio::test]
async fn a_line_the_release_before_wrote_is_reported_as_a_row_that_differs_from_its_lines() {
    let money = Money::start().await;
    let payer = money.member_with_balance(3000).await;
    let merchant = new_member();
    let unknown = new_member();
    money.pay("debit-1", &payer, &merchant, 3000, "90").await;

    as_the_release_before_wrote(money.database.pool(), "old:1", &merchant, 500).await;
    as_the_release_before_wrote(money.database.pool(), "old:2", &unknown, 700).await;

    let reconciliation = money.reconciliation().await;
    let mut expected = vec![
        json!({"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "currency": "KRW", "booked": 2910, "ledgerBalance": 3410, "reserved": 0, "openHolds": 0}),
        json!({"accountType": "MERCHANT_PAYABLES", "accountOwner": unknown, "currency": "KRW", "booked": 0, "ledgerBalance": 700, "reserved": 0, "openHolds": 0}),
    ];
    expected.sort_by_key(|account| account["accountOwner"].as_str().unwrap().to_owned());
    assert_eq!(reconciliation["mismatchedAccountBalanceCount"], 2);
    assert_eq!(
        reconciliation["mismatchedAccountBalances"],
        Value::Array(expected)
    );
    let currencies: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT currency FROM ledger_line WHERE entry_key LIKE 'old:%'",
    )
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(currencies, ["KRW"]);
}

#[tokio::test]
async fn the_migration_fills_the_rows_from_the_journal() {
    let postgres = Postgres::start_unmigrated().await;
    let database = postgres.owner().await;
    let mut before = postgres.migrations();
    before.migrations = before
        .migrations
        .iter()
        .filter(|migration| migration.version < BALANCE_ROWS)
        .cloned()
        .collect();
    before.run(database.pool()).await.unwrap();
    as_the_release_before_wrote(database.pool(), "old:1", "merchant-1", 500).await;
    as_the_release_before_wrote(database.pool(), "old:2", "merchant-1", 250).await;
    as_the_release_before_wrote(database.pool(), "old:3", "merchant-2", 900).await;
    sqlx::query(
        "INSERT INTO wallet (membership_id, balance, aggregate_identifier) VALUES (7, 300, 'w-7')",
    )
    .execute(database.pool())
    .await
    .unwrap();

    postgres.migrations().run(database.pool()).await.unwrap();

    assert_eq!(
        row(database.pool(), "merchant-1").await,
        Some((750, 0, "KRW".to_owned()))
    );
    assert_eq!(
        row(database.pool(), "merchant-2").await,
        Some((900, 0, "KRW".to_owned()))
    );
    let wallet: (i64, String) =
        sqlx::query_as("SELECT reserved, currency FROM wallet WHERE membership_id = 7")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(wallet, (0, "KRW".to_owned()));
}
