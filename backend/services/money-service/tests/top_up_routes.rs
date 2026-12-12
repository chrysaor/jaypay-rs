mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member, new_request_id};

const CALLER: &str = "wallet-service";

async fn stepped(
    money: &Money,
    caller: Option<&str>,
    request_id: &str,
    step: &str,
    body: &Value,
) -> (StatusCode, Value) {
    let mut request = money
        .client()
        .post(format!(
            "{}/ledger/top-ups/{request_id}/{step}",
            money.service
        ))
        .header("content-type", "application/json")
        .body(body.to_string());
    if let Some(caller) = caller {
        request = request.header("x-jaypay-service", caller);
    }
    money.send(request).await
}

async fn step(money: &Money, request_id: &str, step: &str, body: &Value) -> (StatusCode, Value) {
    stepped(money, Some(CALLER), request_id, step, body).await
}

async fn asked(money: &Money, caller: &str, request_id: &str) -> (StatusCode, Value) {
    let request = money
        .client()
        .get(format!("{}/ledger/top-ups/{request_id}", money.service))
        .header("x-jaypay-service", caller);
    money.send(request).await
}

fn top_up(member: &str, amount: i64) -> Value {
    json!({"membershipId": member, "amount": amount})
}

fn held(member: &str, amount: i64, held: &str) -> Value {
    json!({"membershipId": member, "amount": amount, "held": held})
}

fn answered(body: &Value) -> (Option<&str>, Option<&str>) {
    (body["status"].as_str(), body["answer"].as_str())
}

#[tokio::test]
async fn a_credit_puts_the_money_in_the_wallet_once_and_a_repeat_answers_what_it_did_before() {
    let money = Money::start().await;
    let (member, request_id) = (new_member(), new_request_id());

    let (status, first) = step(&money, &request_id, "credit", &top_up(&member, 3000)).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(answered(&first), (Some("SUCCEEDED"), Some("NOW")));
    assert_eq!(first["requestId"], request_id.as_str());

    let (status, again) = step(&money, &request_id, "credit", &top_up(&member, 3000)).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(answered(&again), (Some("SUCCEEDED"), Some("BEFORE")));
    assert_eq!(money.balance_of(&member).await, 3000);

    let (status, found) = asked(&money, CALLER, &request_id).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["status"], "SUCCEEDED");
    assert_eq!(found["amount"], 3000);
    assert_eq!(found["membershipId"], member.as_str());
}

#[tokio::test]
async fn a_void_refuses_a_late_credit_of_the_same_top_up() {
    let money = Money::start().await;
    let (member, request_id) = (new_member(), new_request_id());

    let (status, voided) = step(&money, &request_id, "void", &top_up(&member, 3000)).await;
    assert_eq!(status, StatusCode::OK, "{voided}");
    assert_eq!(answered(&voided), (Some("FAILED"), Some("NOW")));

    let (status, late) = step(&money, &request_id, "credit", &top_up(&member, 3000)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{late}");
    assert_eq!(late["error"], "TOP_UP_STEP_REFUSED");
    assert_eq!(late["status"], "FAILED");
    assert_eq!(money.balance_of(&member).await, 0);
}

#[tokio::test]
async fn money_the_bank_moved_for_a_refused_charge_is_held_and_then_released_once() {
    let money = Money::start().await;
    let (member, request_id) = (new_member(), new_request_id());
    let body = held(&member, 3000, "REFUSED_CHARGE");

    let (status, hold) = step(&money, &request_id, "hold", &body).await;
    assert_eq!(status, StatusCode::OK, "{hold}");
    assert_eq!(
        answered(&hold),
        (Some("CHARGE_REFUSED_BUT_MOVED"), Some("NOW"))
    );

    let (status, released) = step(&money, &request_id, "release", &body).await;
    assert_eq!(status, StatusCode::OK, "{released}");
    assert_eq!(answered(&released), (Some("FAILED"), Some("NOW")));

    let (status, again) = step(&money, &request_id, "release", &body).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(answered(&again), (Some("FAILED"), Some("BEFORE")));
    assert_eq!(money.balance_of(&member).await, 0);
}

#[tokio::test]
async fn a_held_top_up_can_be_credited_from_its_hold() {
    let money = Money::start().await;
    let (member, request_id) = (new_member(), new_request_id());
    let body = held(&member, 3000, "REFUSED_CHARGE");
    let (status, hold) = step(&money, &request_id, "hold", &body).await;
    assert_eq!(status, StatusCode::OK, "{hold}");

    let (status, credited) = step(&money, &request_id, "credit", &body).await;

    assert_eq!(status, StatusCode::OK, "{credited}");
    assert_eq!(answered(&credited), (Some("SUCCEEDED"), Some("NOW")));
    assert_eq!(money.balance_of(&member).await, 3000);
}

#[tokio::test]
async fn a_request_id_sent_again_with_other_content_is_refused() {
    let money = Money::start().await;
    let (member, request_id) = (new_member(), new_request_id());
    let (status, first) = step(&money, &request_id, "credit", &top_up(&member, 3000)).await;
    assert_eq!(status, StatusCode::OK, "{first}");

    let (status, other) = step(&money, &request_id, "credit", &top_up(&member, 4000)).await;

    assert_eq!(status, StatusCode::CONFLICT, "{other}");
    assert_eq!(other["error"], "REQUEST_ID_REUSED");
    assert_eq!(money.balance_of(&member).await, 3000);
}

#[tokio::test]
async fn a_step_that_needs_a_top_up_the_ledger_never_saw_writes_nothing() {
    let money = Money::start().await;
    let (member, request_id) = (new_member(), new_request_id());

    let (status, release) = step(
        &money,
        &request_id,
        "release",
        &held(&member, 3000, "REFUSED_CHARGE"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{release}");
    assert_eq!(release["error"], "TOP_UP_NOT_FOUND");

    let (status, found) = asked(&money, CALLER, &request_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{found}");
    assert_eq!(found["error"], "TOP_UP_NOT_FOUND");
}

#[tokio::test]
async fn only_wallet_service_may_carry_or_ask_for_a_top_up() {
    let money = Money::start().await;
    let (member, request_id) = (new_member(), new_request_id());
    let body = top_up(&member, 3000);

    let (status, unnamed) = stepped(&money, None, &request_id, "credit", &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{unnamed}");
    assert_eq!(unnamed["error"], "SERVICE_NOT_NAMED");

    let (status, other) = stepped(
        &money,
        Some("payment-service"),
        &request_id,
        "credit",
        &body,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{other}");
    assert_eq!(other["error"], "TOP_UPS_NOT_FOR_THIS_SERVICE");

    let (status, asking) = asked(&money, "payment-service", &request_id).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{asking}");
    assert_eq!(money.balance_of(&member).await, 0);
}

#[tokio::test]
async fn a_step_sent_without_the_hold_it_needs_or_with_one_it_does_not_take_is_refused() {
    let money = Money::start().await;
    let (member, request_id) = (new_member(), new_request_id());

    for (name, body) in [
        ("hold", top_up(&member, 3000)),
        ("release", top_up(&member, 3000)),
        ("void", held(&member, 3000, "REFUSED_CHARGE")),
        ("hold", held(&member, 3000, "SOMETHING_ELSE")),
        ("credit", top_up(&member, 0)),
        ("credit", top_up("not-a-member", 3000)),
    ] {
        let (status, refused) = step(&money, &request_id, name, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name} {body} {refused}");
    }
    let (status, found) = asked(&money, CALLER, &request_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{found}");
}
