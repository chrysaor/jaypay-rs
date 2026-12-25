mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Money, change_body, new_member, new_request_id,
    old_top_ups::{self, Left},
};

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
async fn a_credit_records_the_event_the_recharge_notice_is_told_from_once_and_a_void_records_none()
{
    let money = Money::start().await;
    let (member, credited, voided) = (new_member(), new_request_id(), new_request_id());
    const TOLD: &str = "SELECT count(*) FROM outlast_event \
         WHERE event_type = 'wallet-charged-from-bank' \
         AND metadata ->> 'toldFrom' = 'events' AND payload ->> 'requestId' = $1";

    step(&money, &credited, "credit", &top_up(&member, 3000)).await;
    step(&money, &credited, "credit", &top_up(&member, 3000)).await;
    step(&money, &voided, "void", &top_up(&member, 3000)).await;

    assert_eq!(money.count(TOLD, &credited).await, 1);
    assert_eq!(money.count(TOLD, &voided).await, 0);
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
async fn a_refund_the_bank_did_not_confirm_is_held_and_then_released_once() {
    let money = Money::start().await;
    let (member, request_id) = (new_member(), new_request_id());
    let body = held(&member, 3000, "REFUND_UNCONFIRMED");
    let (status, voided) = step(&money, &request_id, "void", &top_up(&member, 3000)).await;
    assert_eq!(status, StatusCode::OK, "{voided}");

    let (status, hold) = step(&money, &request_id, "hold", &body).await;
    assert_eq!(status, StatusCode::OK, "{hold}");
    assert_eq!(answered(&hold), (Some("ROLLBACK_UNCONFIRMED"), Some("NOW")));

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
    let body = held(&member, 3000, "REFUND_UNCONFIRMED");
    let (status, voided) = step(&money, &request_id, "void", &top_up(&member, 3000)).await;
    assert_eq!(status, StatusCode::OK, "{voided}");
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

    for name in ["claim", "credit"] {
        let (status, unnamed) = stepped(&money, None, &request_id, name, &body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{unnamed}");
        assert_eq!(unnamed["error"], "SERVICE_NOT_NAMED");

        let (status, other) =
            stepped(&money, Some("payment-service"), &request_id, name, &body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{other}");
        assert_eq!(other["error"], "TOP_UPS_NOT_FOR_THIS_SERVICE");
    }

    let (status, asking) = asked(&money, "payment-service", &request_id).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{asking}");
    assert_eq!(money.balance_of(&member).await, 0);
}

#[tokio::test]
async fn a_step_sent_without_the_hold_it_needs_or_with_one_it_does_not_take_is_refused() {
    let money = Money::start().await;
    let (member, request_id) = (new_member(), new_request_id());

    for (name, body) in [
        ("claim", held(&member, 3000, "REFUSED_CHARGE")),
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

#[tokio::test]
async fn a_top_up_the_saga_of_money_service_runs_is_left_to_that_saga() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let request_id = old_top_ups::left(&money, &member, 700, Left::Running).await;

    let (status, voided) = step(&money, &request_id, "void", &top_up(&member, 700)).await;

    assert_eq!(status, StatusCode::CONFLICT, "{voided}");
    assert_eq!(voided["error"], "TOP_UP_OPENED_ELSEWHERE");
    let (status, found) = asked(&money, CALLER, &request_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{found}");

    sqlx::query("DELETE FROM outlast_saga WHERE id = $1")
        .bind(&request_id)
        .execute(money.owner.pool())
        .await
        .unwrap();
    let (status, forgotten) = step(&money, &request_id, "void", &top_up(&member, 700)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{forgotten}");
    assert_eq!(forgotten["error"], "TOP_UP_OPENED_ELSEWHERE");
    let status: String =
        sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
            .bind(&request_id)
            .fetch_one(money.database.pool())
            .await
            .unwrap();
    assert_eq!(status, "PENDING");
}

#[tokio::test]
async fn an_old_top_up_is_closed_to_every_step_however_it_ended_and_after_its_saga_was_forgotten() {
    let money = Money::start().await;
    for left in Left::ENDED {
        let member = money.member_with_balance(0).await;
        let request_id = old_top_ups::left(&money, &member, 700, left).await;
        let balance = money.balance_of(&member).await;
        let lines = money
            .count(
                "SELECT count(*) FROM ledger_line WHERE entry_key LIKE '%' || $1",
                &request_id,
            )
            .await;

        for forgotten in [false, true] {
            if forgotten {
                sqlx::query("DELETE FROM outlast_saga WHERE id = $1")
                    .bind(&request_id)
                    .execute(money.owner.pool())
                    .await
                    .unwrap();
            }
            for (name, body) in [
                ("claim", top_up(&member, 700)),
                ("credit", top_up(&member, 700)),
                ("credit", top_up(&member, 800)),
                ("void", top_up(&member, 700)),
                ("hold", held(&member, 700, "REFUND_UNCONFIRMED")),
                ("hold", held(&member, 700, "REFUSED_CHARGE")),
                ("credit", held(&member, 700, "REFUND_UNCONFIRMED")),
                ("credit", held(&member, 700, "REFUSED_CHARGE")),
                ("release", held(&member, 700, "REFUND_UNCONFIRMED")),
                ("release", held(&member, 700, "REFUSED_CHARGE")),
            ] {
                let (status, refused) = step(&money, &request_id, name, &body).await;
                assert_eq!(
                    status,
                    StatusCode::CONFLICT,
                    "{left:?} {forgotten} {name} {refused}"
                );
                assert_eq!(
                    refused["error"], "TOP_UP_OPENED_ELSEWHERE",
                    "{left:?} {forgotten} {name} {body}"
                );
            }
            let (status, found) = asked(&money, CALLER, &request_id).await;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "{left:?} {forgotten} {found}"
            );
        }

        let status: String =
            sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
                .bind(&request_id)
                .fetch_one(money.database.pool())
                .await
                .unwrap();
        assert_eq!(status, left.status(), "{left:?}");
        assert_eq!(money.balance_of(&member).await, balance, "{left:?}");
        assert_eq!(
            money
                .count(
                    "SELECT count(*) FROM ledger_line WHERE entry_key LIKE '%' || $1",
                    &request_id,
                )
                .await,
            lines,
            "{left:?}"
        );
    }
}

#[tokio::test]
async fn a_request_id_that_is_not_well_formed_is_refused_as_such() {
    let money = Money::start().await;

    let (status, refused) =
        step(&money, "not.an.id!", "credit", &top_up(&new_member(), 3000)).await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "INVALID_REQUEST_ID");
    let (status, asking) = asked(&money, CALLER, "not.an.id!").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{asking}");
    assert_eq!(asking["error"], "INVALID_REQUEST_ID");
}

async fn marked_for_review(money: &Money, request_id: &str) -> bool {
    sqlx::query_scalar(
        "SELECT review_needed_at IS NOT NULL FROM wallet_change WHERE request_id = $1",
    )
    .bind(request_id)
    .fetch_one(money.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_refused_charge_wallet_service_held_is_not_a_review_of_money_service() {
    let money = Money::start().await;
    let (member, request_id) = (new_member(), new_request_id());

    let (status, hold) = step(
        &money,
        &request_id,
        "hold",
        &held(&member, 3000, "REFUSED_CHARGE"),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{hold}");
    assert_eq!(
        answered(&hold),
        (Some("CHARGE_REFUSED_BUT_MOVED"), Some("NOW"))
    );
    assert!(!marked_for_review(&money, &request_id).await);
}

#[tokio::test]
async fn a_refused_charge_wallet_service_held_is_credited_or_released_by_wallet_service() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let body = held(&member, 3000, "REFUSED_CHARGE");
    let (credited, released) = (new_request_id(), new_request_id());
    for request_id in [&credited, &released] {
        let (status, hold) = step(&money, request_id, "hold", &body).await;
        assert_eq!(status, StatusCode::OK, "{hold}");
    }

    let (status, credit) = step(&money, &credited, "credit", &body).await;
    assert_eq!(status, StatusCode::OK, "{credit}");
    assert_eq!(answered(&credit), (Some("SUCCEEDED"), Some("NOW")));
    let (status, release) = step(&money, &released, "release", &body).await;
    assert_eq!(status, StatusCode::OK, "{release}");
    assert_eq!(answered(&release), (Some("FAILED"), Some("NOW")));

    assert_eq!(money.balance_of(&member).await, 3000);
    let (status, again) = step(&money, &credited, "credit", &body).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(answered(&again), (Some("SUCCEEDED"), Some("BEFORE")));
    assert_eq!(money.balance_of(&member).await, 3000);
}

#[tokio::test]
async fn a_mark_an_earlier_build_left_on_a_top_up_of_wallet_service_does_not_hold_it() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let request_id = new_request_id();
    let body = held(&member, 3000, "REFUSED_CHARGE");
    let (status, hold) = step(&money, &request_id, "hold", &body).await;
    assert_eq!(status, StatusCode::OK, "{hold}");
    sqlx::query("UPDATE wallet_change SET review_needed_at = now() WHERE request_id = $1")
        .bind(&request_id)
        .execute(money.owner.pool())
        .await
        .unwrap();

    let (status, credit) = step(&money, &request_id, "credit", &body).await;
    assert_eq!(status, StatusCode::OK, "{credit}");
    assert_eq!(answered(&credit), (Some("SUCCEEDED"), Some("NOW")));
    assert_eq!(money.balance_of(&member).await, 3000);
}

#[tokio::test]
async fn an_increase_another_flow_recorded_is_not_a_top_up_of_the_routes() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let request_id = new_request_id();
    let (status, increased) = money
        .post_json("/money/increase", &change_body(&request_id, &member, "700"))
        .await;
    assert_eq!(status, StatusCode::OK, "{increased}");

    let (status, refused) = step(&money, &request_id, "claim", &top_up(&member, 700)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "TOP_UP_OPENED_ELSEWHERE");
    let (status, credited) = step(&money, &request_id, "credit", &top_up(&member, 700)).await;

    assert_eq!(status, StatusCode::CONFLICT, "{credited}");
    assert_eq!(credited["error"], "TOP_UP_OPENED_ELSEWHERE");
    let (status, found) = asked(&money, CALLER, &request_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{found}");
}

#[tokio::test]
async fn money_the_bank_moved_is_recorded_without_asking_for_the_member() {
    let money = Money::start().await;
    let (member, refused, credited, voided) = (
        new_member(),
        new_request_id(),
        new_request_id(),
        new_request_id(),
    );
    money.members.invalid(&member);

    let (status, hold) = step(
        &money,
        &refused,
        "hold",
        &held(&member, 3000, "REFUSED_CHARGE"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hold}");
    let (status, credit) = step(&money, &credited, "credit", &top_up(&member, 3000)).await;
    assert_eq!(status, StatusCode::OK, "{credit}");
    let (status, void) = step(&money, &voided, "void", &top_up(&member, 3000)).await;
    assert_eq!(status, StatusCode::OK, "{void}");

    assert_eq!(money.members.asked(&member), 0);
    assert_eq!(money.balance_of(&member).await, 3000);
}

#[tokio::test]
async fn a_step_answered_not_found_leaves_the_request_id_to_any_flow() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let request_id = new_request_id();
    let (status, release) = step(
        &money,
        &request_id,
        "release",
        &held(&member, 700, "REFUSED_CHARGE"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{release}");
    let (status, increased) = money
        .post_json("/money/increase", &change_body(&request_id, &member, "700"))
        .await;
    assert_eq!(status, StatusCode::OK, "{increased}");

    let (status, credited) = step(&money, &request_id, "credit", &top_up(&member, 700)).await;

    assert_eq!(status, StatusCode::CONFLICT, "{credited}");
    assert_eq!(credited["error"], "TOP_UP_OPENED_ELSEWHERE");
}

#[tokio::test]
async fn a_top_up_the_routes_opened_is_not_a_repeat_of_another_flow() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let request_id = new_request_id();
    let (status, credited) = step(&money, &request_id, "credit", &top_up(&member, 700)).await;
    assert_eq!(status, StatusCode::OK, "{credited}");

    let (status, repeated) = money
        .post_json("/money/increase", &change_body(&request_id, &member, "700"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{repeated}");
    assert_eq!(repeated["error"], "REQUEST_ID_REUSED", "{repeated}");
    assert_eq!(money.balance_of(&member).await, 700);
}

async fn listed(money: &Money, caller: Option<&str>, query: &str) -> (StatusCode, Value) {
    let mut request = money
        .client()
        .get(format!("{}/ledger/top-ups{query}", money.service));
    if let Some(caller) = caller {
        request = request.header("x-jaypay-service", caller);
    }
    money.send(request).await
}

#[tokio::test]
async fn the_ledger_lists_to_wallet_service_the_top_ups_it_opened_with_what_each_credited_and_holds()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let mut ids = [
        new_request_id(),
        new_request_id(),
        new_request_id(),
        new_request_id(),
    ];
    ids.sort();
    let [credited, voided, held_one, released] = &ids;
    for (request_id, steps) in [
        (credited, &["credit"][..]),
        (voided, &["void"][..]),
        (held_one, &["hold"][..]),
        (released, &["hold", "release"][..]),
    ] {
        for name in steps {
            let body = match *name {
                "hold" | "release" => held(&member, 3000, "REFUSED_CHARGE"),
                _ => top_up(&member, 3000),
            };
            let (status, answer) = step(&money, request_id, name, &body).await;
            assert_eq!(status, StatusCode::OK, "{answer}");
        }
    }
    let of_money_service = new_request_id();
    sqlx::query(
        "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
         VALUES ($1, $2::bigint, 'INCREASE', 3000, 'PENDING', now())",
    )
    .bind(&of_money_service)
    .bind(&member)
    .execute(money.owner.pool())
    .await
    .unwrap();

    let (status, page) = listed(&money, Some(CALLER), "").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let shown = |request_id: &str, status: &str, credited: i64, held: i64| {
        json!({
            "requestId": request_id, "membershipId": member, "amount": 3000,
            "status": status, "credited": credited, "held": held,
        })
    };
    assert_eq!(
        page,
        json!({
            "topUps": [
                shown(credited, "SUCCEEDED", 3000, 0),
                shown(voided, "FAILED", 0, 0),
                shown(held_one, "CHARGE_REFUSED_BUT_MOVED", 0, 3000),
                shown(released, "FAILED", 0, 0),
            ],
            "next": null,
        })
    );

    let (status, first) = listed(&money, Some(CALLER), "?size=3").await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["topUps"].as_array().unwrap().len(), 3);
    assert_eq!(first["next"], json!(held_one));
    let (_, rest) = listed(&money, Some(CALLER), &format!("?after={held_one}")).await;
    assert_eq!(rest["topUps"], json!([shown(released, "FAILED", 0, 0)]));
    let (_, only) = listed(&money, Some(CALLER), &format!("?requestId={held_one}")).await;
    assert_eq!(
        only["topUps"],
        json!([shown(held_one, "CHARGE_REFUSED_BUT_MOVED", 0, 3000)])
    );
    let (_, none) = listed(
        &money,
        Some(CALLER),
        &format!("?requestId={of_money_service}"),
    )
    .await;
    assert_eq!(none["topUps"], json!([]));

    let (status, refused) = listed(&money, Some("payment-service"), "").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    let (status, refused) = listed(&money, None, "").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    let (status, refused) = listed(&money, Some(CALLER), "?membershipId=1").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
}

#[tokio::test]
async fn a_claim_blocks_another_increase_without_crediting_the_wallet() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let request_id = new_request_id();
    let body = top_up(&member, 700);

    for answer in ["NOW", "BEFORE"] {
        let (status, claim) = step(&money, &request_id, "claim", &body).await;
        assert_eq!(status, StatusCode::OK, "{claim}");
        assert_eq!(answered(&claim), (Some("PENDING"), Some(answer)));
    }
    let (status, increased) = money
        .post_json("/money/increase", &change_body(&request_id, &member, "700"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{increased}");
    assert_eq!(increased["error"], "REQUEST_ID_REUSED");
    assert_eq!(money.balance_of(&member).await, 0);
    let (status, used) = money
        .send(
            money
                .client()
                .get(format!("{}/ledger/request-ids/{request_id}", money.service))
                .header("x-jaypay-service", CALLER),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{used}");
    assert_eq!(used["use"], "WALLET_TOP_UP", "{used}");
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_line WHERE entry_key LIKE '%' || $1",
                &request_id,
            )
            .await,
        0
    );

    let (status, voided) = step(&money, &request_id, "void", &body).await;
    assert_eq!(status, StatusCode::OK, "{voided}");
    let (status, late) = step(&money, &request_id, "claim", &body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{late}");
    assert_eq!(money.balance_of(&member).await, 0);
}

#[tokio::test]
async fn simultaneous_claims_share_one_pending_top_up_and_cannot_reopen_a_credit() {
    let money = Money::start().await;
    let (member, request_id) = (new_member(), new_request_id());
    let body = top_up(&member, 700);
    let replica = Money::start_on(money.postgres.clone()).await;
    let (first, second) = tokio::join!(
        step(&money, &request_id, "claim", &body),
        step(&replica, &request_id, "claim", &body),
    );
    assert_eq!(first.0, StatusCode::OK, "{}", first.1);
    assert_eq!(second.0, StatusCode::OK, "{}", second.1);
    let mut answers = [answered(&first.1), answered(&second.1)];
    answers.sort();
    assert_eq!(
        answers,
        [
            (Some("PENDING"), Some("BEFORE")),
            (Some("PENDING"), Some("NOW"))
        ]
    );
    for other in [top_up(&member, 701), top_up(&new_member(), 700)] {
        let (status, refused) = step(&money, &request_id, "claim", &other).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "REQUEST_ID_REUSED");
    }
    for answer in ["NOW", "BEFORE"] {
        let (status, credited) = step(&money, &request_id, "credit", &body).await;
        assert_eq!(status, StatusCode::OK, "{credited}");
        assert_eq!(answered(&credited), (Some("SUCCEEDED"), Some(answer)));
    }
    let (status, late) = step(&money, &request_id, "claim", &body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{late}");
    assert_eq!(money.balance_of(&member).await, 700);
}

#[tokio::test]
async fn a_claim_and_a_direct_increase_racing_on_two_instances_have_one_winner() {
    let money = Money::start().await;
    let replica = Money::start_on(money.postgres.clone()).await;
    let (member, request_id) = (new_member(), new_request_id());
    let body = top_up(&member, 700);
    let direct = change_body(&request_id, &member, "500");
    let ((claim_status, claim), (direct_status, increase)) = tokio::join!(
        step(&money, &request_id, "claim", &body),
        replica.post_json("/money/increase", &direct),
    );
    if claim_status == StatusCode::OK {
        assert_eq!(answered(&claim), (Some("PENDING"), Some("NOW")));
        assert_eq!(direct_status, StatusCode::CONFLICT, "{increase}");
        assert_eq!(increase["error"], "REQUEST_ID_REUSED");
        assert_eq!(money.balance_of(&member).await, 0);
        let (status, credit) = step(&replica, &request_id, "credit", &body).await;
        assert_eq!(status, StatusCode::OK, "{credit}");
        assert_eq!(money.balance_of(&member).await, 700);
    } else {
        assert_eq!(claim_status, StatusCode::CONFLICT, "{claim}");
        assert_eq!(claim["error"], "TOP_UP_OPENED_ELSEWHERE");
        assert_eq!(direct_status, StatusCode::OK, "{increase}");
        assert_eq!(money.balance_of(&member).await, 500);
    }
}

#[tokio::test]
async fn a_void_racing_a_claim_on_another_instance_always_closes_the_request() {
    let money = Money::start().await;
    let replica = Money::start_on(money.postgres.clone()).await;
    let (member, request_id) = (new_member(), new_request_id());
    let body = top_up(&member, 700);
    let ((claim_status, claim), (void_status, voided)) = tokio::join!(
        step(&money, &request_id, "claim", &body),
        step(&replica, &request_id, "void", &body),
    );
    assert_eq!(void_status, StatusCode::OK, "{voided}");
    assert_eq!(answered(&voided), (Some("FAILED"), Some("NOW")));
    match claim_status {
        StatusCode::OK => assert_eq!(answered(&claim), (Some("PENDING"), Some("NOW"))),
        StatusCode::CONFLICT => assert_eq!(claim["error"], "TOP_UP_STEP_REFUSED"),
        _ => panic!("{claim_status} {claim}"),
    }
    for name in ["claim", "credit"] {
        let (status, late) = step(&money, &request_id, name, &body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{late}");
        assert_eq!(late["status"], "FAILED");
    }
    assert_eq!(money.balance_of(&member).await, 0);
}
