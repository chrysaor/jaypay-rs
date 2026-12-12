mod support;

use money_service::failpoints::MONEY_AFTER_COMMIT;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member, new_request_id, payment_body};

const CALLER: &str = "payment-service";

async fn asked(money: &Money, caller: Option<&str>, path: &str) -> (StatusCode, Value) {
    let mut request = money.client().get(format!("{}{path}", money.service));
    if let Some(caller) = caller {
        request = request.header("x-jaypay-service", caller);
    }
    money.send(request).await
}

async fn paid(money: &Money, id: &str, payer: &str) -> Option<StatusCode> {
    money
        .client()
        .post(format!("{}/money/decrease", money.service))
        .header("content-type", "application/json")
        .header("x-jaypay-service", CALLER)
        .body(payment_body(id, payer, &new_member(), 3000, "90"))
        .send()
        .await
        .ok()
        .map(|answer| answer.status())
}

#[tokio::test]
async fn a_command_is_answered_by_its_identity_from_the_ledger_and_one_it_does_not_hold_as_not_known()
 {
    let money = Money::start().await;
    let payer = money.member_with_balance(5000).await;
    let id = new_request_id();
    assert_eq!(paid(&money, &id, &payer).await, Some(StatusCode::OK));
    let unknown = new_request_id();

    let (found, command) = asked(
        &money,
        Some(CALLER),
        &format!("/ledger/commands/CHANGE/{id}"),
    )
    .await;
    let (not_held, nothing) = asked(
        &money,
        Some(CALLER),
        &format!("/ledger/commands/CHANGE/{unknown}"),
    )
    .await;

    assert_eq!(found, StatusCode::OK, "{command}");
    assert_eq!(command["known"], true);
    assert_eq!(command["scope"], "CHANGE");
    assert_eq!(command["businessId"], id.as_str());
    assert_eq!(command["operation"], "PAYMENT");
    assert_eq!(command["caller"], CALLER);
    assert_eq!(command["result"], "SUCCEEDED");
    assert_eq!(command["entryKeys"], json!([id]));
    assert!(command["recordedAt"].is_string(), "{command}");
    assert!(command["resultAt"].is_string(), "{command}");
    assert_eq!(not_held, StatusCode::OK, "{nothing}");
    assert_eq!(
        nothing,
        json!({"scope": "CHANGE", "businessId": unknown, "known": false})
    );
}

#[tokio::test]
async fn a_command_is_asked_only_by_a_named_service_that_may_and_by_an_identity_the_ledger_can_hold()
 {
    let money = Money::start().await;
    let id = new_request_id();
    let path = format!("/ledger/commands/CHANGE/{id}");

    let (unnamed, _) = asked(&money, None, &path).await;
    let (other, refused) = asked(&money, Some("banking-service"), &path).await;
    let (no_scope, invalid) = asked(
        &money,
        Some(CALLER),
        &format!("/ledger/commands/WALLET/{id}"),
    )
    .await;
    let (too_long, _) = asked(
        &money,
        Some(CALLER),
        &format!("/ledger/commands/CHANGE/{}", "a".repeat(201)),
    )
    .await;
    let (remittance, _) = asked(&money, Some("remittance-service"), &path).await;

    assert_eq!(unnamed, StatusCode::FORBIDDEN);
    assert_eq!(other, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "COMMANDS_NOT_FOR_THIS_SERVICE");
    assert_eq!(no_scope, StatusCode::BAD_REQUEST, "{invalid}");
    assert_eq!(invalid["error"], "INVALID_COMMAND_IDENTITY");
    assert_eq!(too_long, StatusCode::BAD_REQUEST);
    assert_eq!(remittance, StatusCode::OK);
}

#[tokio::test]
async fn a_service_is_refused_the_result_of_a_command_another_caller_sent() {
    let money = Money::start().await;
    let payer = money.member_with_balance(5000).await;
    let id = new_request_id();
    assert_eq!(paid(&money, &id, &payer).await, Some(StatusCode::OK));
    let path = format!("/ledger/commands/CHANGE/{id}");

    let (other, refused) = asked(&money, Some("remittance-service"), &path).await;
    let (own, _) = asked(&money, Some(CALLER), &path).await;

    assert_eq!(other, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "COMMAND_OF_ANOTHER_CALLER");
    assert_eq!(own, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_lost_the_answer_after_the_commit_asks_by_the_identity_and_gets_the_posted_result()
 {
    let money = Money::start().await;
    let failpoints = money.settings.failpoints.clone();
    let payer = money.member_with_balance(5000).await;
    let id = new_request_id();

    fail_parallel::cfg(failpoints.clone(), MONEY_AFTER_COMMIT, "panic").unwrap();
    let answer = paid(&money, &id, &payer).await;
    fail_parallel::remove(failpoints.clone(), MONEY_AFTER_COMMIT);
    let (found, command) = asked(
        &money,
        Some(CALLER),
        &format!("/ledger/commands/CHANGE/{id}"),
    )
    .await;

    assert_ne!(answer, Some(StatusCode::OK));
    assert_eq!(found, StatusCode::OK, "{command}");
    assert_eq!(command["known"], true);
    assert_eq!(command["result"], "SUCCEEDED");
    assert_eq!(command["entryKeys"], json!([id]));
    assert_eq!(money.balance_of(&payer).await, 2000);
}
