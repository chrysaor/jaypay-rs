mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::Money;

const LIST: &str = "/ledger/open-items";

async fn line(pool: &PgPool, key: &str, kind: &str, owner: &str, amount: i64, age: i64) {
    sqlx::query(
        "INSERT INTO ledger_entry (entry_key, recorded_at) \
         VALUES ($1, now() - make_interval(secs => $2)) ON CONFLICT DO NOTHING",
    )
    .bind(key)
    .bind(age as f64)
    .execute(pool)
    .await
    .unwrap();
    for (kind, owner, signed) in [(kind, owner, amount), ("BANK", "", -amount)] {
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

fn owners_and_amounts(listed: &Value) -> Vec<(String, i64)> {
    listed
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["accountOwner"].as_str().unwrap().to_owned(),
                item["amount"].as_i64().unwrap(),
            )
        })
        .collect()
}

#[tokio::test]
async fn two_open_items_that_cancel_in_the_sum_of_a_clearing_account_are_each_listed_with_their_age()
 {
    let money = Money::start().await;
    let pool = money.database.pool();
    line(
        pool,
        "open-1",
        "BANK_TRANSFER_CLEARING",
        "payout-1",
        400,
        7200,
    )
    .await;
    line(
        pool,
        "open-2",
        "BANK_TRANSFER_CLEARING",
        "payout-2",
        -400,
        60,
    )
    .await;
    line(
        pool,
        "open-3",
        "BANK_TRANSFER_CLEARING",
        "payout-3",
        900,
        500,
    )
    .await;
    line(
        pool,
        "closed-3",
        "BANK_TRANSFER_CLEARING",
        "payout-3",
        -900,
        400,
    )
    .await;
    line(pool, "open-4", "RECHARGE_SUSPENSE", "recharge-4", -250, 30).await;

    let balance = money.reconciliation().await["bankTransferClearing"]["balance"].clone();
    let (status, transfers) = money
        .get(&format!("{LIST}?account=BANK_TRANSFER_CLEARING"))
        .await;
    let (_, old) = money
        .get(&format!(
            "{LIST}?account=BANK_TRANSFER_CLEARING&olderThanSeconds=3600"
        ))
        .await;
    let (_, suspense) = money
        .get(&format!("{LIST}?account=RECHARGE_SUSPENSE"))
        .await;

    assert_eq!(balance, 0);
    assert_eq!(status, StatusCode::OK, "{transfers}");
    assert_eq!(
        owners_and_amounts(&transfers),
        vec![("payout-1".to_owned(), 400), ("payout-2".to_owned(), -400)]
    );
    assert_eq!(transfers[0]["accountType"], "BANK_TRANSFER_CLEARING");
    assert_eq!(transfers[0]["currency"], "KRW");
    assert!(transfers[0]["ageSeconds"].as_i64().unwrap() >= 7200);
    assert!(transfers[1]["ageSeconds"].as_i64().unwrap() < 3600);
    assert!(transfers[0]["openedAt"].is_string(), "{transfers}");
    assert_eq!(owners_and_amounts(&old), vec![("payout-1".to_owned(), 400)]);
    assert_eq!(
        owners_and_amounts(&suspense),
        vec![("recharge-4".to_owned(), -250)]
    );
}

#[tokio::test]
async fn open_items_are_listed_only_for_a_clearing_or_a_suspense_account_named_once() {
    let money = Money::start().await;

    let (none, _) = money.get(LIST).await;
    let (wallet, refused) = money.get(&format!("{LIST}?account=WALLET")).await;
    let (twice, _) = money
        .get(&format!(
            "{LIST}?account=RECHARGE_SUSPENSE&account=BANK_TRANSFER_CLEARING"
        ))
        .await;
    let (age, of_the_age) = money
        .get(&format!(
            "{LIST}?account=RECHARGE_SUSPENSE&olderThanSeconds=x"
        ))
        .await;
    let (empty, nothing) = money
        .get(&format!("{LIST}?account=DIRECT_TOP_UP_CLEARING"))
        .await;

    assert_eq!(none, StatusCode::BAD_REQUEST);
    assert_eq!(wallet, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(
        refused["error"], "INVALID_ACCOUNT_OF_OPEN_ITEMS",
        "{refused}"
    );
    assert_eq!(twice, StatusCode::BAD_REQUEST);
    assert_eq!(age, StatusCode::BAD_REQUEST);
    assert_eq!(of_the_age["error"], "INVALID_AGE", "{of_the_age}");
    assert_eq!(empty, StatusCode::OK);
    assert_eq!(nothing, json!([]));
}
