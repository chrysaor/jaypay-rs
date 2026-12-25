mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::Connection as _;

use support::Money;

const KIM: &str = "operator-kim";
const LEE: &str = "operator-lee";
const LIST: &str = "/ledger/clearing/direct-top-ups";

async fn by(money: &Money, staff: &str, path: &str, body: Value) -> (StatusCode, Value) {
    money
        .send(
            money
                .client()
                .post(format!("{}{path}", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-staff", staff)
                .body(body.to_string()),
        )
        .await
}

fn settlement(outcome: &str) -> Value {
    json!({
        "outcome": outcome,
        "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
        "reason": "The statement of the bank shows the deposit",
        "reference": "statement 2026-12-09 line 4",
    })
}

async fn open_items(money: &Money) -> Vec<Value> {
    let (status, listed) = money.get(LIST).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    listed["directTopUps"].as_array().unwrap().clone()
}

async fn settle(money: &Money, staff: &str, item: &Value, outcome: &str) -> (StatusCode, Value) {
    let path = format!("{LIST}/{}/settle", item["requestId"].as_str().unwrap());
    by(money, staff, &path, settlement(outcome)).await
}

async fn figures(money: &Money) -> (i64, i64, i64, i64) {
    let reconciled = money.reconciliation().await;
    (
        reconciled["bank"].as_i64().unwrap(),
        reconciled["adjustments"].as_i64().unwrap(),
        reconciled["directTopUpClearing"]["balance"]
            .as_i64()
            .unwrap(),
        reconciled["difference"].as_i64().unwrap(),
    )
}

async fn settlements(money: &Money) -> i64 {
    money
        .count(
            "SELECT count(*) FROM ledger_adjustment WHERE proposed_by = $1",
            KIM,
        )
        .await
}

#[tokio::test]
async fn a_direct_top_up_recorded_after_the_clock_of_the_database_is_listed_with_an_age_of_zero() {
    let money = Money::start().await;
    money.member_with_balance(700).await;
    money
        .execute("UPDATE ledger_entry SET recorded_at = now() + interval '1 minute'")
        .await;

    let listed = open_items(&money).await;

    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["ageSeconds"], 0, "{listed:?}");
}

#[tokio::test]
async fn a_direct_top_up_is_an_open_item_with_its_member_and_its_age_until_it_is_settled_once_as_received_by_the_bank()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(700).await;

    let listed = open_items(&money).await;
    let (_, none_that_old) = money.get(&format!("{LIST}?olderThanSeconds=86400")).await;
    let before = figures(&money).await;
    let (first, settled) = settle(&money, KIM, &listed[0], "RECEIVED_BY_THE_BANK").await;
    let raised = control_revision(&money).await;
    let (again, refused) = settle(&money, KIM, &listed[0], "RECEIVED_BY_THE_BANK").await;
    assert_eq!(control_revision(&money).await, raised);

    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["membershipId"], member, "{listed:?}");
    assert_eq!(listed[0]["amount"], 700, "{listed:?}");
    assert!(listed[0]["ageSeconds"].as_i64().unwrap() >= 0, "{listed:?}");
    assert!(listed[0]["openedAt"].is_string(), "{listed:?}");
    assert_eq!(none_that_old["directTopUps"], json!([]));
    assert_eq!(before, (0, 0, 700, 0));
    assert_eq!(first, StatusCode::OK, "{settled}");
    assert_eq!(settled["outcome"], "RECEIVED_BY_THE_BANK", "{settled}");
    assert_eq!(settled["amount"], 700, "{settled}");
    assert_eq!(again, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "CLEARING_ITEM_NOT_OPEN", "{refused}");
    assert_eq!(figures(&money).await, (700, 0, 0, 0));
    assert_eq!(open_items(&money).await, Vec::<Value>::new());
    assert_eq!(settlements(&money).await, 1);
    assert_eq!(money.balance_of(&member).await, 700);
}

#[tokio::test]
async fn a_direct_top_up_whose_money_never_came_is_written_off_once_against_the_adjustments() {
    let money = Money::start().await;
    money.member_with_balance(700).await;
    let listed = open_items(&money).await;

    let (first, settled) = settle(&money, KIM, &listed[0], "WRITTEN_OFF").await;
    let (again, _) = settle(&money, KIM, &listed[0], "RECEIVED_BY_THE_BANK").await;

    assert_eq!(first, StatusCode::OK, "{settled}");
    assert_eq!(again, StatusCode::CONFLICT);
    assert_eq!(figures(&money).await, (0, 700, 0, 0));
    assert_eq!(open_items(&money).await, Vec::<Value>::new());
    assert_eq!(settlements(&money).await, 1);
}

#[tokio::test]
async fn a_settlement_without_evidence_with_an_unknown_outcome_or_of_no_open_item_changes_nothing()
{
    let money = Money::start().await;
    money.member_with_balance(700).await;
    let listed = open_items(&money).await;
    let path = format!("{LIST}/{}/settle", listed[0]["requestId"].as_str().unwrap());
    let mut unproven = settlement("RECEIVED_BY_THE_BANK");
    unproven.as_object_mut().unwrap().remove("reference");

    let (without_evidence, _) = by(&money, KIM, &path, unproven).await;
    let (unknown_outcome, answer) = by(&money, KIM, &path, settlement("FORGOTTEN")).await;
    let (no_item, _) = by(
        &money,
        KIM,
        &format!("{LIST}/never-topped-up/settle"),
        settlement("WRITTEN_OFF"),
    )
    .await;

    assert_eq!(without_evidence, StatusCode::BAD_REQUEST);
    assert_eq!(unknown_outcome, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"], "SETTLEMENT_OUTCOME_UNKNOWN", "{answer}");
    assert_eq!(no_item, StatusCode::CONFLICT);
    assert_eq!(open_items(&money).await.len(), 1);
    assert_eq!(settlements(&money).await, 0);
}

#[tokio::test]
async fn a_settlement_above_the_limit_waits_for_a_second_person_and_is_carried_out_once() {
    let money = Money::start().await;
    money.member_with_balance(200_000).await;
    let listed = open_items(&money).await;

    let (asked, waiting) = settle(&money, KIM, &listed[0], "RECEIVED_BY_THE_BANK").await;
    let (asked_again, _) = settle(&money, KIM, &listed[0], "WRITTEN_OFF").await;
    let still_open = open_items(&money).await.len();
    let (approved, carried_out) = by(
        &money,
        LEE,
        &format!("/money/approvals/{}/approve", waiting["approvalId"]),
        json!({"reasonCode": "OTHER", "reason": "Checked the statement"}),
    )
    .await;
    let (after, _) = settle(&money, KIM, &listed[0], "RECEIVED_BY_THE_BANK").await;

    assert_eq!(asked, StatusCode::ACCEPTED, "{waiting}");
    assert_eq!(waiting["needed"], "SECOND_PERSON", "{waiting}");
    assert_eq!(asked_again, StatusCode::CONFLICT);
    assert_eq!(still_open, 1);
    assert_eq!(approved, StatusCode::OK, "{carried_out}");
    assert_eq!(carried_out["status"], "CARRIED_OUT", "{carried_out}");
    assert_eq!(after, StatusCode::CONFLICT);
    assert_eq!(figures(&money).await, (200_000, 0, 0, 0));
    assert_eq!(open_items(&money).await, Vec::<Value>::new());
    assert_eq!(settlements(&money).await, 1);
}

async fn control_revision(money: &Money) -> i64 {
    let mut connection = sqlx::PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    let revision = sqlx::query_scalar("SELECT revision FROM payout_control")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    connection.close().await.unwrap();
    revision
}
