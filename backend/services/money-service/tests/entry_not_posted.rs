mod support;

use money_service::failpoints::{
    entries_holding_are_not_postable, entries_holding_are_postable_again,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, TEST_TIMEOUT, banking::Banking, change_body, new_request_id};

type Noted = (String, String, String, i64);
type ClosedRow = (i64, Option<String>, Option<String>, Option<String>);

const STEPS_AT_MOST: usize = 50;
const KIM: &str = "operator-kim";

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
async fn a_change_whose_key_another_entry_holds_moves_nothing_and_leaves_a_row() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let top_up = new_request_id();
    let id = format!("{top_up}-held");
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
        .bind(&id)
        .execute(money.database.pool())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         VALUES ($1, 'BANK', '', 700), ($1, 'RECHARGE_SUSPENSE', $2, -700)",
    )
    .bind(&id)
    .bind(&top_up)
    .execute(money.database.pool())
    .await
    .unwrap();

    let (status, answer) = money
        .post_json("/money/decrease", &change_body(&id, &member, "300"))
        .await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!(answer["error"], "ENTRY_NOT_POSTABLE", "{answer}");
    assert_eq!(money.balance_of(&member).await, 1000);
    let rows = noted(&money, &id).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].0, id);
    assert_eq!(rows[0].1, "KEY_OF_ANOTHER_ENTRY");
    assert_eq!(rows[0].2, "POST /money/decrease");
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

    let close = format!("/ledger/entries-not-posted/{}/close", listed[0]["defectId"]);
    let why = json!({"reasonCode": "SYSTEM_FAULT", "reason": "The builder is fixed", "reference": "INC-52"});
    let (unnamed, _) = closed_by(&money, None, &close, &why).await;
    let (closed, answer) = closed_by(&money, Some(KIM), &close, &why).await;
    let (again, refused) = closed_by(&money, Some(KIM), &close, &why).await;
    let (unknown, _) = closed_by(
        &money,
        Some(KIM),
        "/ledger/entries-not-posted/0/close",
        &why,
    )
    .await;
    let (met_again, _) = money.post_json("/money/decrease", &body).await;

    assert_eq!(unnamed, StatusCode::FORBIDDEN);
    assert_eq!(closed, StatusCode::OK, "{answer}");
    assert_eq!(again, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "ENTRY_NOT_POSTED_CLOSED");
    assert_eq!(unknown, StatusCode::NOT_FOUND);
    assert_eq!(met_again, StatusCode::INTERNAL_SERVER_ERROR);
    let rows: Vec<ClosedRow> = sqlx::query_as(
        "SELECT times, closed_by, closed_reason_code, closed_reference FROM entry_not_posted \
         WHERE position($1 in entry_key) > 0 ORDER BY defect_id",
    )
    .bind(&id)
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            (
                2,
                Some(KIM.to_owned()),
                Some("SYSTEM_FAULT".to_owned()),
                Some("INC-52".to_owned())
            ),
            (1, None, None, None)
        ]
    );
}

#[tokio::test]
async fn a_change_voided_after_such_an_entry_stays_void_once_the_entry_can_be_posted() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    for change in ["/money/decrease", "/money/increase"] {
        let id = new_request_id();
        let body = change_body(&id, &member, "300");
        let void = format!("{change}/void");
        entries_holding_are_not_postable(&id);

        let (met, defect) = money.post_json(change, &body).await;
        let (_, voided) = money.post_json(&void, &body).await;
        entries_holding_are_postable_again(&id);
        let (late, refused) = money.post_json(change, &body).await;

        assert_eq!(met, StatusCode::INTERNAL_SERVER_ERROR, "{defect}");
        assert_eq!(defect["error"], "ENTRY_NOT_POSTABLE", "{defect}");
        assert_eq!(defect["entryKey"], id.as_str(), "{defect}");
        assert_eq!(defect["reason"], "NOT_BALANCED", "{defect}");
        assert_eq!(voided, json!({ "requestId": id, "outcome": "VOIDED" }));
        assert_eq!(late, StatusCode::OK, "{refused}");
        assert_eq!(refused["moneyChangingResultStatus"], 4, "{refused}");
        assert_eq!(money.balance_of(&member).await, 1000);
        assert_eq!(
            money
                .count(
                    "SELECT count(*) FROM ledger_entry WHERE entry_key = $1",
                    &id
                )
                .await,
            0
        );
    }
    assert_eq!(money.reconciliation().await["mismatchedWalletCount"], 0);
}

#[tokio::test]
async fn a_change_applied_once_the_entry_can_be_posted_answers_its_void_as_applied() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let id = new_request_id();
    let body = change_body(&id, &member, "300");
    entries_holding_are_not_postable(&id);

    let (met, _) = money.post_json("/money/decrease", &body).await;
    entries_holding_are_postable_again(&id);
    let (late, applied) = money.post_json("/money/decrease", &body).await;
    let (_, voided) = money.post_json("/money/decrease/void", &body).await;

    assert_eq!(met, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(late, StatusCode::OK, "{applied}");
    assert_eq!(applied["moneyChangingResultStatus"], 1, "{applied}");
    assert_eq!(voided, json!({ "requestId": id, "outcome": "APPLIED" }));
    assert_eq!(money.balance_of(&member).await, 700);
}

async fn closed_by(
    money: &Money,
    staff: Option<&str>,
    path: &str,
    body: &Value,
) -> (StatusCode, Value) {
    let mut request = money
        .client()
        .post(format!("{}{path}", money.service))
        .header("content-type", "application/json");
    if let Some(staff) = staff {
        request = request.header("x-jaypay-staff", staff);
    }
    money.send(request.body(body.to_string())).await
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
    let mut settled = false;
    for _ in 0..STEPS_AT_MOST {
        money.new_steps_are_due().await;
        if let Ok(None) = process.steps.run_once().await {
            settled = true;
            break;
        }
    }
    assert!(settled, "the steps of the recharge never came to rest");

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
