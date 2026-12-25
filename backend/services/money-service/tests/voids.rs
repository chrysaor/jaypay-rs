mod support;

use std::sync::Arc;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, change_body, new_request_id};

const PAIRS: usize = 50;
const AMOUNT: i64 = 700;
const INCREASE: &str = "/money/increase";
const VOID: &str = "/money/increase/void";

async fn ask(money: &Money, path: &str, request_id: &str, member: &str) -> (StatusCode, Value) {
    money
        .post_json(path, &change_body(request_id, member, &AMOUNT.to_string()))
        .await
}

async fn stored_status(money: &Money, request_id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
        .bind(request_id)
        .fetch_optional(money.database.pool())
        .await
        .unwrap()
}

async fn ledger_entries_of(money: &Money, request_id: &str) -> i64 {
    money
        .count(
            "SELECT count(*) FROM ledger_entry WHERE entry_key = $1",
            request_id,
        )
        .await
}

#[tokio::test]
async fn an_increase_that_arrives_after_its_void_is_refused_and_moves_no_money() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let request_id = new_request_id();

    let voided = ask(&money, VOID, &request_id, &member).await;
    let late = ask(&money, INCREASE, &request_id, &member).await;
    let later = ask(&money, INCREASE, &request_id, &member).await;

    assert_eq!(voided.0, StatusCode::OK, "{}", voided.1);
    assert_eq!(
        voided.1,
        json!({ "requestId": request_id, "outcome": "VOIDED" })
    );
    for refused in [late, later] {
        assert_eq!(refused.0, StatusCode::OK, "{}", refused.1);
        assert_eq!(
            refused.1,
            json!({
                "moneyChangingRequestId": request_id,
                "moneyChangingType": 1,
                "moneyChangingResultStatus": 4,
                "amount": AMOUNT,
            })
        );
    }
    assert_eq!(money.balance_of(&member).await, 1000);
    assert_eq!(
        stored_status(&money, &request_id).await.as_deref(),
        Some("VOIDED")
    );
    assert_eq!(ledger_entries_of(&money, &request_id).await, 0);
    assert_eq!(money.reconciliation().await["mismatchedWalletCount"], 0);
}

#[tokio::test]
async fn a_void_sent_again_answers_the_same_and_stores_one_row() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let request_id = new_request_id();

    let first = ask(&money, VOID, &request_id, &member).await;
    let again = ask(&money, VOID, &request_id, &member).await;

    assert_eq!(first.0, StatusCode::OK, "{}", first.1);
    assert_eq!(again, first);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM wallet_change WHERE request_id = $1",
                &request_id
            )
            .await,
        1
    );
}

#[tokio::test]
async fn an_increase_that_was_applied_is_not_voided_and_stays_applied() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let request_id = new_request_id();
    money.applied(INCREASE, &request_id, &member, AMOUNT).await;

    let refused = ask(&money, VOID, &request_id, &member).await;
    let again = ask(&money, INCREASE, &request_id, &member).await;

    assert_eq!(refused.0, StatusCode::OK, "{}", refused.1);
    assert_eq!(
        refused.1,
        json!({ "requestId": request_id, "outcome": "APPLIED" })
    );
    assert_eq!(again.0, StatusCode::OK, "{}", again.1);
    assert_eq!(again.1["moneyChangingResultStatus"], 1);
    assert_eq!(money.balance_of(&member).await, 1000 + AMOUNT);
    assert_eq!(
        stored_status(&money, &request_id).await.as_deref(),
        Some("SUCCEEDED")
    );
    assert_eq!(ledger_entries_of(&money, &request_id).await, 1);
}

#[tokio::test]
async fn an_increase_that_failed_answers_a_void_as_failed_and_keeps_its_row() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    money.members.invalid(&member);
    let request_id = new_request_id();
    let failed = ask(&money, INCREASE, &request_id, &member).await;
    assert_eq!(failed.1["moneyChangingResultStatus"], 2, "{}", failed.1);

    let voided = ask(&money, VOID, &request_id, &member).await;

    assert_eq!(voided.0, StatusCode::OK, "{}", voided.1);
    assert_eq!(
        voided.1,
        json!({ "requestId": request_id, "outcome": "FAILED" })
    );
    assert_eq!(
        stored_status(&money, &request_id).await.as_deref(),
        Some("FAILED")
    );
    assert_eq!(money.balance_of(&member).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_void_and_an_increase_at_once_end_with_exactly_one_of_them() {
    let money = Arc::new(Money::start().await);
    let member = money.member_with_balance(0).await;
    let mut applied = 0;
    let mut voided = 0;

    for pair in 0..PAIRS {
        let request_id = new_request_id();
        let increase = {
            let (money, request_id, member) = (money.clone(), request_id.clone(), member.clone());
            async move { ask(&money, INCREASE, &request_id, &member).await }
        };
        let void = {
            let (money, request_id, member) = (money.clone(), request_id.clone(), member.clone());
            async move { ask(&money, VOID, &request_id, &member).await }
        };
        let (increase, void) = if pair % 2 == 0 {
            let (increase, void) = (tokio::spawn(increase), tokio::spawn(void));
            (increase.await.unwrap(), void.await.unwrap())
        } else {
            let (void, increase) = (tokio::spawn(void), tokio::spawn(increase));
            (increase.await.unwrap(), void.await.unwrap())
        };

        let said = format!("pair {pair}: increase {increase:?}, void {void:?}");
        let stored = stored_status(&money, &request_id).await;
        assert_eq!(increase.0, StatusCode::OK, "{said}");
        assert_eq!(void.0, StatusCode::OK, "{said}");
        if increase.1["moneyChangingResultStatus"] == 1 {
            assert_eq!(void.1["outcome"], "APPLIED", "{said}");
            assert_eq!(stored.as_deref(), Some("SUCCEEDED"), "{said}");
            assert_eq!(ledger_entries_of(&money, &request_id).await, 1, "{said}");
            applied += 1;
        } else {
            assert_eq!(increase.1["moneyChangingResultStatus"], 4, "{said}");
            assert_eq!(void.1["outcome"], "VOIDED", "{said}");
            assert_eq!(stored.as_deref(), Some("VOIDED"), "{said}");
            assert_eq!(ledger_entries_of(&money, &request_id).await, 0, "{said}");
            voided += 1;
        }
        assert_eq!(money.balance_of(&member).await, applied * AMOUNT, "{said}");
    }

    assert_eq!(applied + voided, i64::try_from(PAIRS).unwrap());
    assert_eq!(money.reconciliation().await["mismatchedWalletCount"], 0);
}

#[tokio::test]
async fn a_void_of_another_change_than_the_one_stored_is_refused_and_a_voided_id_takes_no_other_change()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let applied = new_request_id();
    money.applied(INCREASE, &applied, &member, AMOUNT).await;
    let voided = new_request_id();
    ask(&money, VOID, &voided, &member).await;

    let other_amount = money
        .post_json(VOID, &change_body(&applied, &member, "1"))
        .await;
    let decrease = ask(&money, "/money/decrease", &voided, &member).await;
    let other_increase = money
        .post_json(INCREASE, &change_body(&voided, &member, "1"))
        .await;

    for refused in [other_amount, decrease, other_increase] {
        assert_eq!(refused.0, StatusCode::CONFLICT, "{}", refused.1);
        assert_eq!(refused.1["error"], "REQUEST_ID_REUSED");
    }
    assert_eq!(money.balance_of(&member).await, 1000 + AMOUNT);
    assert_eq!(
        stored_status(&money, &applied).await.as_deref(),
        Some("SUCCEEDED")
    );
    assert_eq!(
        stored_status(&money, &voided).await.as_deref(),
        Some("VOIDED")
    );
}

#[tokio::test]
async fn a_change_that_still_runs_is_not_voided() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    for status in ["PENDING", "ROLLBACK_UNCONFIRMED"] {
        let request_id = new_request_id();
        money
            .execute(&format!(
                "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
                 VALUES ('{request_id}', {member}, 'INCREASE', {AMOUNT}, '{status}', now())"
            ))
            .await;

        let refused = ask(&money, VOID, &request_id, &member).await;

        assert_eq!(refused.0, StatusCode::OK, "{status} {}", refused.1);
        assert_eq!(
            refused.1,
            json!({ "requestId": request_id, "outcome": "NOT_SETTLED" }),
            "{status}"
        );
        assert_eq!(
            stored_status(&money, &request_id).await.as_deref(),
            Some(status)
        );
    }
}

#[tokio::test]
async fn a_void_with_a_malformed_body_is_refused_and_stores_nothing() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;

    let no_amount = money
        .post_json(
            VOID,
            &json!({ "requestId": new_request_id(), "targetMembershipId": member }).to_string(),
        )
        .await;
    let no_member = money
        .post_json(VOID, &change_body(&new_request_id(), "m-7", "10"))
        .await;
    let no_id = money
        .post_json(VOID, &change_body("has spaces", &member, "10"))
        .await;

    assert_eq!(no_amount.0, StatusCode::BAD_REQUEST);
    assert_eq!(no_amount.1["error"], "INVALID_AMOUNT");
    assert_eq!(no_member.1["error"], "INVALID_MEMBERSHIP_ID");
    assert_eq!(no_id.1["error"], "INVALID_REQUEST_ID");
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM wallet_change WHERE membership_id = $1::bigint",
                &member
            )
            .await,
        0
    );
}

#[tokio::test]
async fn a_voided_increase_is_not_listed_as_a_top_up() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    ask(&money, VOID, &new_request_id(), &member).await;

    let (status, top_ups) = money.get(&format!("/money/top-ups/{member}")).await;

    assert_eq!(status, StatusCode::OK, "{top_ups}");
    assert_eq!(top_ups, json!({ "topUps": [], "nextBefore": null }));
}
