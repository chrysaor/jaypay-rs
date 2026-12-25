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
    listed["openItems"]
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
    assert_eq!(
        transfers["openItems"][0]["accountType"],
        "BANK_TRANSFER_CLEARING"
    );
    assert_eq!(transfers["openItems"][0]["currency"], "KRW");
    assert!(transfers["openItems"][0]["ageSeconds"].as_i64().unwrap() >= 7200);
    assert!(transfers["openItems"][1]["ageSeconds"].as_i64().unwrap() < 3600);
    assert!(
        transfers["openItems"][0]["openedAt"].is_string(),
        "{transfers}"
    );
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
    assert_eq!(
        nothing,
        json!({ "openItems": [], "nextAfter": null, "total": 0 })
    );
}

async fn line_at(pool: &PgPool, key: &str, kind: &str, owner: &str, amount: i64, at: &str) {
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, $2::timestamptz)")
        .bind(key)
        .bind(at)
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

fn owners(page: &Value, field: &str, owner: &str) -> Vec<String> {
    page[field]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item[owner].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn open_items_and_open_direct_top_ups_page_oldest_first_after_a_mark_that_tells_items_of_the_same_time_apart()
 {
    let money = Money::start().await;
    let pool = money.database.pool();
    for (kind, prefix) in [
        ("BANK_TRANSFER_CLEARING", "payout"),
        ("DIRECT_TOP_UP_CLEARING", "top-up"),
    ] {
        for (owner, at) in [
            ("c", "2026-12-02T00:00:00Z"),
            ("b", "2026-12-01T00:00:00Z"),
            ("a", "2026-12-01T00:00:00Z"),
        ] {
            line_at(
                pool,
                &format!("{prefix}-{owner}"),
                kind,
                &format!("{prefix}-{owner}"),
                100,
                at,
            )
            .await;
        }
    }
    let items = format!("{LIST}?account=BANK_TRANSFER_CLEARING");
    let direct = "/ledger/clearing/direct-top-ups";

    for (path, field, owner, prefix) in [
        (items.as_str(), "openItems", "accountOwner", "payout"),
        (direct, "directTopUps", "requestId", "top-up"),
    ] {
        let joined = if path.contains('?') { '&' } else { '?' };
        let (status, first) = money.get(&format!("{path}{joined}size=2")).await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(
            owners(&first, field, owner),
            [format!("{prefix}-a"), format!("{prefix}-b")]
        );
        assert_eq!(first["total"], 3);
        let next = first["nextAfter"].as_str().unwrap().to_owned();
        let (_, second) = money
            .get(&format!(
                "{path}{joined}size=2&after={}",
                urlencoding(&next)
            ))
            .await;
        assert_eq!(owners(&second, field, owner), [format!("{prefix}-c")]);
        assert_eq!(second["nextAfter"], Value::Null);
        assert_eq!(second["total"], 3);

        for refused in [
            "size=0",
            "after=x",
            "size=1&size=2",
            "before=1",
            "after=1.aa%F0%9F%92%B5",
        ]
        .into_iter()
        .filter(|refused| field == "openItems" || !refused.contains("%F0"))
        {
            let (status, answer) = money.get(&format!("{path}{joined}{refused}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
            assert_eq!(answer["error"], "INVALID_QUEUE_PAGE", "{refused}");
        }
        let (_, unasked) = money.get(path).await;
        assert_eq!(owners(&unasked, field, owner).len(), 3, "{unasked}");
        assert_eq!(unasked["nextAfter"], Value::Null, "{unasked}");
        assert_eq!(unasked["total"], 3, "{unasked}");
    }
}

#[tokio::test]
async fn a_request_without_a_page_gets_the_first_fifty_open_items_and_the_mark_of_the_next_page() {
    let money = Money::start().await;
    let pool = money.database.pool();
    for number in 0..51 {
        for (kind, prefix) in [
            ("BANK_TRANSFER_CLEARING", "payout"),
            ("DIRECT_TOP_UP_CLEARING", "top-up"),
        ] {
            let name = format!("{prefix}-{number:02}");
            line_at(pool, &name, kind, &name, 100, "2026-12-01T00:00:00Z").await;
        }
    }

    for (path, field, owner, last) in [
        (
            "/ledger/open-items?account=BANK_TRANSFER_CLEARING&",
            "openItems",
            "accountOwner",
            "payout-50",
        ),
        (
            "/ledger/clearing/direct-top-ups?",
            "directTopUps",
            "requestId",
            "top-up-50",
        ),
    ] {
        let (status, first) = money.get(path.trim_end_matches(['&', '?'])).await;
        assert_eq!(status, StatusCode::OK, "{first}");
        let mark = urlencoding(first["nextAfter"].as_str().unwrap());
        let (_, second) = money.get(&format!("{path}after={mark}")).await;

        assert_eq!(owners(&first, field, owner).len(), 50);
        assert_eq!(first["total"], 51);
        assert_eq!(owners(&second, field, owner), [last]);
        assert_eq!(second["nextAfter"], Value::Null);
    }
}

fn urlencoding(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}
