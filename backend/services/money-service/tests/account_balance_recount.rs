mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{sync::Arc, time::Duration};

use support::{Money, new_member};

const KIM: &str = "operator-kim";
const THE_RECOUNT_HAS_REACHED_THE_ROW: Duration = Duration::from_millis(500);
const RECOUNT: &str = "/ledger/account-balances/recount";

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

fn recount_of(kind: &str, owner: &str) -> Value {
    json!({
        "accountType": kind,
        "accountOwner": owner,
        "reasonCode": "SYSTEM_FAULT",
        "reason": "The release before wrote lines while this one was rolled out",
    })
}

async fn by(money: &Money, staff: Option<&str>, body: Value) -> (StatusCode, Value) {
    let mut request = money
        .client()
        .post(format!("{}{RECOUNT}", money.service))
        .header("content-type", "application/json");
    if let Some(staff) = staff {
        request = request.header("x-jaypay-staff", staff);
    }
    money.send(request.body(body.to_string())).await
}

async fn booked(pool: &PgPool, merchant: &str) -> Option<i64> {
    sqlx::query_scalar(
        "SELECT booked FROM account_balance \
         WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
    )
    .bind(merchant)
    .fetch_optional(pool)
    .await
    .unwrap()
}

async fn recounts(pool: &PgPool) -> Vec<(String, Option<i64>, i64, String, String, String)> {
    sqlx::query_as(
        "SELECT account_owner, booked_before, booked_after, staff, reason_code, reason \
         FROM account_balance_recount ORDER BY recount_id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_row_that_differs_from_its_lines_is_counted_again_from_the_journal_once_with_who_and_why()
{
    let money = Money::start().await;
    let pool = money.database.pool();
    let payer = money.member_with_balance(6000).await;
    let with_a_row = new_member();
    let without_a_row = new_member();
    money
        .pay(
            &format!("payment-{}-decrease", new_member()),
            &payer,
            &with_a_row,
            1000,
            "0",
        )
        .await;
    as_the_release_before_wrote(pool, &format!("before-{with_a_row}"), &with_a_row, 500).await;
    as_the_release_before_wrote(
        pool,
        &format!("before-{without_a_row}"),
        &without_a_row,
        300,
    )
    .await;
    let differed = money.reconciliation().await["mismatchedAccountBalanceCount"].clone();

    let (first, counted) = by(
        &money,
        Some(KIM),
        recount_of("MERCHANT_PAYABLES", &with_a_row),
    )
    .await;
    let (second, opened) = by(
        &money,
        Some(KIM),
        recount_of("MERCHANT_PAYABLES", &without_a_row),
    )
    .await;
    let (again, refused) = by(
        &money,
        Some(KIM),
        recount_of("MERCHANT_PAYABLES", &with_a_row),
    )
    .await;

    assert_eq!(differed, 2);
    assert_eq!(first, StatusCode::OK, "{counted}");
    assert_eq!(counted["accountType"], "MERCHANT_PAYABLES", "{counted}");
    assert_eq!(counted["accountOwner"], with_a_row, "{counted}");
    assert_eq!(counted["currency"], "KRW", "{counted}");
    assert_eq!(counted["bookedBefore"], 1000, "{counted}");
    assert_eq!(counted["bookedAfter"], 1500, "{counted}");
    assert!(counted["recountId"].is_i64(), "{counted}");
    assert_eq!(second, StatusCode::OK, "{opened}");
    assert_eq!(opened["bookedBefore"], Value::Null, "{opened}");
    assert_eq!(opened["bookedAfter"], 300, "{opened}");
    assert_eq!(again, StatusCode::CONFLICT, "{refused}");
    assert_eq!(
        refused["error"], "ACCOUNT_BALANCE_NOT_DIFFERENT",
        "{refused}"
    );
    assert_eq!(booked(pool, &with_a_row).await, Some(1500));
    assert_eq!(booked(pool, &without_a_row).await, Some(300));
    assert_eq!(
        money.reconciliation().await["mismatchedAccountBalanceCount"],
        0
    );
    assert_eq!(
        recounts(pool).await,
        vec![
            (
                with_a_row,
                Some(1000),
                1500,
                KIM.to_owned(),
                "SYSTEM_FAULT".to_owned(),
                "The release before wrote lines while this one was rolled out".to_owned(),
            ),
            (
                without_a_row,
                None,
                300,
                KIM.to_owned(),
                "SYSTEM_FAULT".to_owned(),
                "The release before wrote lines while this one was rolled out".to_owned(),
            ),
        ]
    );
}

#[tokio::test]
async fn a_recount_without_a_staff_member_without_a_reason_or_of_an_account_with_no_row_changes_nothing()
 {
    let money = Money::start().await;
    let pool = money.database.pool();
    let merchant = new_member();
    as_the_release_before_wrote(pool, &format!("before-{merchant}"), &merchant, 500).await;
    let mut unexplained = recount_of("MERCHANT_PAYABLES", &merchant);
    unexplained.as_object_mut().unwrap().remove("reason");
    let mut in_another_currency = recount_of("MERCHANT_PAYABLES", &merchant);
    in_another_currency["currency"] = json!("USD");

    let (unnamed, _) = by(&money, None, recount_of("MERCHANT_PAYABLES", &merchant)).await;
    let (no_reason, _) = by(&money, Some(KIM), unexplained).await;
    let (wallet, of_a_wallet) = by(&money, Some(KIM), recount_of("WALLET", &merchant)).await;
    let (bank, _) = by(&money, Some(KIM), recount_of("BANK", "")).await;
    let (unknown, _) = by(&money, Some(KIM), recount_of("NO_SUCH_ACCOUNT", &merchant)).await;
    let (no_owner, _) = by(&money, Some(KIM), recount_of("MERCHANT_PAYABLES", "")).await;
    let (other, nothing_there) = by(&money, Some(KIM), in_another_currency).await;

    assert_eq!(unnamed, StatusCode::FORBIDDEN);
    assert_eq!(no_reason, StatusCode::BAD_REQUEST);
    assert_eq!(wallet, StatusCode::BAD_REQUEST, "{of_a_wallet}");
    assert_eq!(of_a_wallet["error"], "INVALID_ACCOUNT_TO_RECOUNT");
    assert_eq!(bank, StatusCode::BAD_REQUEST);
    assert_eq!(unknown, StatusCode::BAD_REQUEST);
    assert_eq!(no_owner, StatusCode::BAD_REQUEST);
    assert_eq!(other, StatusCode::CONFLICT, "{nothing_there}");
    assert_eq!(booked(pool, &merchant).await, None);
    assert_eq!(recounts(pool).await, vec![]);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM account_balance WHERE account_owner = $1",
                &merchant
            )
            .await,
        0
    );
}

#[tokio::test]
async fn a_recount_waits_for_an_entry_that_holds_the_row_and_counts_its_lines() {
    let money = Arc::new(Money::start().await);
    let pool = money.database.pool();
    let merchant = new_member();
    as_the_release_before_wrote(pool, &format!("before-{merchant}"), &merchant, 500).await;
    let mut entry = pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO account_balance (account_type, account_owner, currency, booked) \
         VALUES ('MERCHANT_PAYABLES', $1, 'KRW', 1000)",
    )
    .bind(&merchant)
    .execute(&mut *entry)
    .await
    .unwrap();
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
        .bind(format!("held-{merchant}"))
        .execute(&mut *entry)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         VALUES ($1, 'MERCHANT_PAYABLES', $2, -1000), ($1, 'BANK', '', 1000)",
    )
    .bind(format!("held-{merchant}"))
    .bind(&merchant)
    .execute(&mut *entry)
    .await
    .unwrap();

    let recount = tokio::spawn({
        let (money, merchant) = (money.clone(), merchant.clone());
        async move {
            by(
                &money,
                Some(KIM),
                recount_of("MERCHANT_PAYABLES", &merchant),
            )
            .await
        }
    });
    tokio::time::sleep(THE_RECOUNT_HAS_REACHED_THE_ROW).await;
    let waited = !recount.is_finished();
    entry.commit().await.unwrap();
    let (status, counted) = recount.await.unwrap();

    assert!(waited);
    assert_eq!(status, StatusCode::OK, "{counted}");
    assert_eq!(counted["bookedBefore"], 1000, "{counted}");
    assert_eq!(counted["bookedAfter"], 1500, "{counted}");
    assert_eq!(booked(pool, &merchant).await, Some(1500));
}
