mod support;

use money_service::failpoints::entries_holding_are_not_postable;
use reqwest::StatusCode;
use serde_json::Value;
use support::{Money, TEST_TIMEOUT, banking::Banking, change_body, new_request_id};

type Noted = (String, String, String, i64);

async fn noted(money: &Money, part_of_the_key: &str) -> Vec<Noted> {
    sqlx::query_as(
        "SELECT entry_key, reason, met_at, times FROM entry_not_posted \
         WHERE position($1 in entry_key) > 0 ORDER BY met_at",
    )
    .bind(part_of_the_key)
    .fetch_all(money.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_request_that_meets_an_entry_that_cannot_be_posted_answers_the_defect_and_leaves_a_row() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let id = new_request_id();
    entries_holding_are_not_postable(&id);
    let body = change_body(&id, &member, "300");

    let (first, answer) = money.post_json("/money/decrease", &body).await;
    let (second, _) = money.post_json("/money/decrease", &body).await;

    assert_eq!(first, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!(second, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(answer["error"], "ENTRY_NOT_POSTABLE", "{answer}");
    assert_eq!(money.balance_of(&member).await, 1000);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE position($1 in entry_key) > 0",
                &id
            )
            .await,
        0
    );
    let rows = noted(&money, &id).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].1, "NOT_BALANCED");
    assert_eq!(rows[0].2, "POST /money/decrease");
    assert_eq!(rows[0].3, 2);
    let (status, listed) = money.get("/ledger/entries-not-posted").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let listed: Vec<&Value> = listed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["entryKey"].as_str().unwrap().contains(&id))
        .collect();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["reason"], "NOT_BALANCED");
    assert_eq!(listed[0]["metAt"], "POST /money/decrease");
    assert_eq!(listed[0]["times"], 2);
    let metrics = jaypay_common::metrics::Metrics::default();
    money_service::adapter::metrics::GaveUpGauges::new(&metrics)
        .read(money.database.pool())
        .await
        .unwrap();
    let text = metrics.encode();
    assert!(
        text.lines()
            .any(|line| line == "jaypay_entries_not_posted 1.0"),
        "{text}"
    );
}

#[tokio::test]
async fn a_step_of_the_recharge_that_meets_such_an_entry_leaves_a_row_and_its_message_shows_why() {
    let banking = Banking::default();
    let money = Money::start_recharging(&banking, TEST_TIMEOUT).await;
    let process = money.process().await;
    let member = money.member_with_balance(0).await;
    let id = new_request_id();
    entries_holding_are_not_postable(&id);

    let (status, body) = money
        .post_json("/money/increase-eda", &change_body(&id, &member, "700"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    loop {
        money.new_steps_are_due().await;
        if let Ok(None) = process.steps.run_once().await {
            break;
        }
    }

    assert_eq!(money.balance_of(&member).await, 0);
    let rows = noted(&money, &id).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].1, "NOT_BALANCED");
    assert_eq!(rows[0].2, "recharge saga: Credit");
    let errors: Vec<Option<String>> =
        sqlx::query_scalar("SELECT last_error FROM outlast_outbox WHERE attempts > 0")
            .fetch_all(money.database.pool())
            .await
            .unwrap();
    assert!(
        errors
            .iter()
            .flatten()
            .any(|error| error.contains("ENTRY_NOT_POSTABLE") && error.contains(&id)),
        "{errors:?}"
    );
}
