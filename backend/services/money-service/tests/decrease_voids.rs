mod support;

use std::sync::Arc;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, change_body, new_member, new_request_id};

const PAIRS: usize = 30;
const AMOUNT: i64 = 700;
const DECREASE: &str = "/money/decrease";
const VOID: &str = "/money/decrease/void";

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
async fn a_decrease_that_arrives_after_its_void_is_refused_and_moves_no_money() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let merchant = new_member();
    let request_id = new_request_id();
    let payment = json!({"requestId": request_id, "targetMembershipId": member, "amount": AMOUNT, "merchantId": merchant, "fee": 7}).to_string();

    let voided = ask(&money, VOID, &request_id, &member).await;
    let again = ask(&money, VOID, &request_id, &member).await;
    let late = ask(&money, DECREASE, &request_id, &member).await;
    let late_payment = money.post_json(DECREASE, &payment).await;

    assert_eq!(voided.0, StatusCode::OK, "{}", voided.1);
    assert_eq!(
        voided.1,
        json!({ "requestId": request_id, "outcome": "VOIDED" })
    );
    assert_eq!(again, voided);
    for refused in [late, late_payment] {
        assert_eq!(refused.0, StatusCode::OK, "{}", refused.1);
        assert_eq!(
            refused.1,
            json!({
                "moneyChangingRequestId": request_id,
                "moneyChangingType": 2,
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
async fn a_decrease_that_was_applied_or_that_failed_is_not_voided_and_the_void_says_which() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let poor = money.member_with_balance(10).await;
    let (applied, failed) = (new_request_id(), new_request_id());
    money.applied(DECREASE, &applied, &member, AMOUNT).await;
    let refused = ask(&money, DECREASE, &failed, &poor).await;
    assert_eq!(refused.1["moneyChangingResultStatus"], 2, "{}", refused.1);

    let of_applied = ask(&money, VOID, &applied, &member).await;
    let of_failed = ask(&money, VOID, &failed, &poor).await;

    assert_eq!(
        of_applied.1,
        json!({ "requestId": applied, "outcome": "APPLIED" })
    );
    assert_eq!(
        of_failed.1,
        json!({ "requestId": failed, "outcome": "FAILED" })
    );
    assert_eq!(money.balance_of(&member).await, 1000 - AMOUNT);
    assert_eq!(money.balance_of(&poor).await, 10);
    assert_eq!(
        stored_status(&money, &applied).await.as_deref(),
        Some("SUCCEEDED")
    );
    assert_eq!(
        stored_status(&money, &failed).await.as_deref(),
        Some("FAILED")
    );
}

#[tokio::test]
async fn a_void_of_another_change_than_the_decrease_stored_is_refused() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let other = money.member_with_balance(1000).await;
    let request_id = new_request_id();
    money.applied(DECREASE, &request_id, &member, AMOUNT).await;

    let of_another_member = ask(&money, VOID, &request_id, &other).await;
    let of_another_amount = money
        .post_json(VOID, &change_body(&request_id, &member, "701"))
        .await;
    let as_an_increase = ask(&money, "/money/increase/void", &request_id, &member).await;

    for refused in [of_another_member, of_another_amount, as_an_increase] {
        assert_eq!(refused.0, StatusCode::CONFLICT, "{}", refused.1);
        assert_eq!(refused.1["error"], "REQUEST_ID_REUSED");
    }
    assert_eq!(
        stored_status(&money, &request_id).await.as_deref(),
        Some("SUCCEEDED")
    );
}

#[tokio::test]
async fn a_refund_of_a_voided_decrease_is_refused_because_it_never_applied() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let request_id = new_request_id();
    ask(&money, VOID, &request_id, &member).await;

    let refund = money.refund(&new_request_id(), &request_id).await;

    assert_eq!(refund.0, StatusCode::CONFLICT, "{}", refund.1);
    assert_eq!(refund.1["reason"], "DECREASE_NOT_APPLIED");
    assert_eq!(money.balance_of(&member).await, 1000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_void_and_a_decrease_at_once_end_with_exactly_one_of_them() {
    let money = Arc::new(Money::start().await);
    let start = AMOUNT * i64::try_from(PAIRS).unwrap();
    let member = money.member_with_balance(start).await;
    let mut applied = 0;
    let mut voided = 0;

    for pair in 0..PAIRS {
        let request_id = new_request_id();
        let decrease = {
            let (money, request_id, member) = (money.clone(), request_id.clone(), member.clone());
            async move { ask(&money, DECREASE, &request_id, &member).await }
        };
        let void = {
            let (money, request_id, member) = (money.clone(), request_id.clone(), member.clone());
            async move { ask(&money, VOID, &request_id, &member).await }
        };
        let (decrease, void) = if pair % 2 == 0 {
            let (decrease, void) = (tokio::spawn(decrease), tokio::spawn(void));
            (decrease.await.unwrap(), void.await.unwrap())
        } else {
            let (void, decrease) = (tokio::spawn(void), tokio::spawn(decrease));
            (decrease.await.unwrap(), void.await.unwrap())
        };

        let said = format!("pair {pair}: decrease {decrease:?}, void {void:?}");
        let stored = stored_status(&money, &request_id).await;
        assert_eq!(decrease.0, StatusCode::OK, "{said}");
        assert_eq!(void.0, StatusCode::OK, "{said}");
        if decrease.1["moneyChangingResultStatus"] == 1 {
            assert_eq!(void.1["outcome"], "APPLIED", "{said}");
            assert_eq!(stored.as_deref(), Some("SUCCEEDED"), "{said}");
            assert_eq!(ledger_entries_of(&money, &request_id).await, 1, "{said}");
            applied += 1;
        } else {
            assert_eq!(decrease.1["moneyChangingResultStatus"], 4, "{said}");
            assert_eq!(void.1["outcome"], "VOIDED", "{said}");
            assert_eq!(stored.as_deref(), Some("VOIDED"), "{said}");
            assert_eq!(ledger_entries_of(&money, &request_id).await, 0, "{said}");
            voided += 1;
        }
        assert_eq!(
            money.balance_of(&member).await,
            start - applied * AMOUNT,
            "{said}"
        );
    }

    assert_eq!(applied + voided, i64::try_from(PAIRS).unwrap());
    assert_eq!(money.reconciliation().await["mismatchedWalletCount"], 0);
}
