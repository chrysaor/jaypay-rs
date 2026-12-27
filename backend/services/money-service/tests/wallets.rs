mod support;

use std::sync::Arc;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Money, assert_default_error, assert_refused, change_body, concurrently, logged, new_member,
    new_request_id, refund_body,
};

const CONCURRENT_REQUESTS: usize = 40;
const INCREASE: &str = "/money/increase";
const DECREASE: &str = "/money/decrease";

async fn recorded_changes_of(money: &Money, member: &str) -> i64 {
    money
        .count(
            "SELECT count(*) FROM wallet_change WHERE membership_id = $1::bigint",
            member,
        )
        .await
}

#[tokio::test]
async fn refuses_an_amount_that_is_not_a_positive_whole_number_within_the_limit_and_changes_nothing()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;

    for amount in [
        "-1000",
        "0",
        "10000001",
        "1.5",
        "1.0",
        "1e2",
        "\"100\"",
        "\"ten\"",
        "null",
        "9223372036854775808",
        "true",
        "[1]",
    ] {
        for path in [INCREASE, DECREASE] {
            let (status, body) = money
                .post_json(path, &change_body(&new_request_id(), &member, amount))
                .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {amount}");
            assert!(
                body["error"] == "INVALID_AMOUNT" || body["error"] == "INVALID_REQUEST",
                "{path} {amount} {body}"
            );
        }
    }

    assert_eq!(money.balance_of(&member).await, 5000);
    assert_eq!(recorded_changes_of(&money, &member).await, 1);
}

#[tokio::test]
async fn names_the_limit_and_the_fields_it_refuses() {
    let money = Money::start().await;
    let member = new_member();

    let (status, body) = money
        .post_json(INCREASE, &change_body(&new_request_id(), &member, "0"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_refused(
        &body,
        "INVALID_AMOUNT",
        "Send an amount that is a whole number from 1 to 10000000.",
    );

    let (status, body) = money
        .post_json(INCREASE, &change_body(&new_request_id(), "m-7", "10"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_refused(
        &body,
        "INVALID_MEMBERSHIP_ID",
        "Send the targetMembershipId as a member number.",
    );

    let (status, body) = money
        .post_json(INCREASE, &change_body("has spaces", &member, "10"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_refused(
        &body,
        "INVALID_REQUEST_ID",
        "Send a requestId of 1 to 64 letters, digits, '-' or '_'.",
    );

    for unreadable in ["{", "[]", r#"{"requestId":{"a":1}}"#] {
        let (status, body) = money.post_json(DECREASE, unreadable).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{unreadable}");
        assert_refused(
            &body,
            "INVALID_REQUEST",
            "Send a JSON body with requestId, targetMembershipId and amount.",
        );
    }

    let (status, body) = money
        .send(
            money
                .client()
                .post(format!("{}{INCREASE}", money.service))
                .header("content-type", "text/plain")
                .body(change_body(&new_request_id(), &member, "10")),
        )
        .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_default_error(&body, 415, "Unsupported Media Type", INCREASE);
}

#[tokio::test]
async fn refuses_a_change_without_a_usable_request_id() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;

    for request_id in ["", r#""requestId":"","#, r#""requestId":"has spaces","#] {
        let (status, body) = money
            .post_json(
                INCREASE,
                &format!(r#"{{{request_id}"targetMembershipId":"{member}","amount":1000}}"#),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{request_id}");
        assert_eq!(body["error"], "INVALID_REQUEST_ID", "{request_id}");
    }

    let (status, _) = money
        .post_json(INCREASE, &change_body(&"a".repeat(65), &member, "1000"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    money
        .applied(INCREASE, &"a".repeat(64), &member, 1000)
        .await;

    assert_eq!(money.balance_of(&member).await, 6000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_first_top_ups_of_one_member_all_count_and_share_one_wallet() {
    let money = Arc::new(Money::start().await);
    let member = Arc::new(new_member());

    let results = concurrently(CONCURRENT_REQUESTS, || {
        let (money, member) = (money.clone(), member.clone());
        async move {
            money
                .change(INCREASE, &new_request_id(), &member, 1000)
                .await
        }
    })
    .await;

    for result in &results {
        assert_eq!(result["moneyChangingResultStatus"], 1, "{result}");
    }
    assert_eq!(
        money.balance_of(&member).await,
        i64::try_from(CONCURRENT_REQUESTS).unwrap() * 1000
    );
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM wallet WHERE membership_id = $1::bigint",
                &member
            )
            .await,
        1
    );
}

#[tokio::test]
async fn refuses_a_decrease_beyond_the_balance_and_keeps_the_balance() {
    let money = Money::start().await;
    let member = money.member_with_balance(3000).await;

    let refused = money
        .change(DECREASE, &new_request_id(), &member, 5000)
        .await;

    assert_eq!(refused["moneyChangingType"], 2);
    assert_eq!(refused["moneyChangingResultStatus"], 2);
    assert_eq!(money.balance_of(&member).await, 3000);
}

#[tokio::test]
async fn lowers_the_balance_by_the_amount_and_answers_the_change() {
    let money = Money::start().await;
    let member = money.member_with_balance(3000).await;
    let request_id = new_request_id();

    let lowered = money.change(DECREASE, &request_id, &member, 1200).await;

    assert_eq!(
        lowered,
        json!({
            "moneyChangingRequestId": request_id,
            "moneyChangingType": 2,
            "moneyChangingResultStatus": 1,
            "amount": 1200,
        })
    );
    assert_eq!(money.balance_of(&member).await, 1800);
}

#[tokio::test]
async fn charges_the_wallet_of_a_valid_member_and_answers_the_change() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = new_request_id();

    let charged = money.change(INCREASE, &request_id, &member, 1000).await;

    assert_eq!(
        charged,
        json!({
            "moneyChangingRequestId": request_id,
            "moneyChangingType": 1,
            "moneyChangingResultStatus": 1,
            "amount": 1000,
        })
    );
    let (status, wallets) = money
        .post_json(
            "/money/member-money",
            &json!({ "targetMembershipIds": [member] }).to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(wallets[0]["membershipId"], member.as_str());
    assert!(wallets[0]["memberMoneyId"].is_string());
    assert_eq!(wallets[0]["balance"], 1000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_decreases_never_take_the_balance_below_zero() {
    let money = Arc::new(Money::start().await);
    let member = Arc::new(money.member_with_balance(10000).await);

    let results = concurrently(CONCURRENT_REQUESTS, || {
        let (money, member) = (money.clone(), member.clone());
        async move {
            money
                .change(DECREASE, &new_request_id(), &member, 1000)
                .await
        }
    })
    .await;

    assert_eq!(
        results
            .iter()
            .filter(|result| result["moneyChangingResultStatus"] == 1)
            .count(),
        10
    );
    assert_eq!(money.balance_of(&member).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeated_request_is_applied_once_and_answers_with_the_first_result() {
    let money = Arc::new(Money::start().await);
    let member = Arc::new(money.member_with_balance(0).await);
    let request_id = Arc::new(new_request_id());

    let first = money.change(INCREASE, &request_id, &member, 1000).await;
    let repeats = concurrently(CONCURRENT_REQUESTS, || {
        let (money, member, request_id) = (money.clone(), member.clone(), request_id.clone());
        async move { money.change(INCREASE, &request_id, &member, 1000).await }
    })
    .await;

    for repeat in repeats {
        assert_eq!(repeat, first);
    }
    assert_eq!(money.balance_of(&member).await, 1000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_copies_of_one_decrease_lower_the_balance_once() {
    let money = Arc::new(Money::start().await);
    let member = Arc::new(money.member_with_balance(5000).await);
    let request_id = Arc::new(new_request_id());

    let results = concurrently(CONCURRENT_REQUESTS, || {
        let (money, member, request_id) = (money.clone(), member.clone(), request_id.clone());
        async move { money.change(DECREASE, &request_id, &member, 1000).await }
    })
    .await;

    for result in &results {
        assert_eq!(result, &results[0]);
    }
    assert_eq!(results[0]["moneyChangingResultStatus"], 1);
    assert_eq!(money.balance_of(&member).await, 4000);
}

#[tokio::test]
async fn refuses_a_request_id_reused_for_a_different_change() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let request_id = new_request_id();
    money.applied(INCREASE, &request_id, &member, 1000).await;

    for (path, other_member, amount) in [
        (INCREASE, member.as_str(), "2000"),
        (DECREASE, member.as_str(), "1000"),
        (INCREASE, "1", "1000"),
    ] {
        let (status, body) = money
            .post_json(path, &change_body(&request_id, other_member, amount))
            .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_refused(
            &body,
            "REQUEST_ID_REUSED",
            "This requestId was already used for a different change.",
        );
    }

    assert_eq!(money.balance_of(&member).await, 6000);
}

#[tokio::test]
async fn keeps_balances_beyond_the_int_range() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;

    for _ in 0..300 {
        money
            .applied(INCREASE, &new_request_id(), &member, 10_000_000)
            .await;
    }

    assert_eq!(money.balance_of(&member).await, 3_000_000_000);
}

#[tokio::test]
async fn a_change_asked_while_membership_service_fails_is_applied_once_when_the_same_request_comes_back()
 {
    let money = Money::start().await;
    for (path, after) in [(INCREASE, 8000), (DECREASE, 2000)] {
        let member = money.member_with_balance(5000).await;
        let request_id = new_request_id();
        money.members.unanswered(&member);

        let ((status, body), logs) =
            logged(money.post_json(path, &change_body(&request_id, &member, "3000"))).await;
        money.members.recover(&member);

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
        assert_refused(
            &body,
            "MEMBERSHIP_NOT_CONFIRMED",
            "The member could not be checked, so nothing changed. Send the same request again.",
        );
        let warnings: Vec<_> = logs
            .text()
            .lines()
            .filter(|line| line.contains("WARN"))
            .map(str::to_owned)
            .collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("membership-service did not confirm a member")
                && warnings[0].contains(&format!("membership_id=\"{member}\""))
                && warnings[0].contains("status=503"),
            "{warnings:?}"
        );
        assert_eq!(money.balance_of(&member).await, 5000);
        assert_eq!(recorded_changes_of(&money, &member).await, 1);

        let after_recovery = money.change(path, &request_id, &member, 3000).await;
        let repeated = money.change(path, &request_id, &member, 3000).await;

        assert_eq!(after_recovery["moneyChangingResultStatus"], 1);
        assert_eq!(repeated, after_recovery);
        assert_eq!(money.balance_of(&member).await, after);
    }
}

#[tokio::test]
async fn a_refund_of_a_succeeded_decrease_gives_the_money_back_whatever_the_member_state_is_now() {
    let money = Money::start().await;
    for unanswered in [false, true] {
        let member = money.member_with_balance(5000).await;
        let decrease = new_request_id();
        money.applied(DECREASE, &decrease, &member, 2000).await;
        let refund_id = new_request_id();
        if unanswered {
            money.members.unanswered(&member);
        } else {
            money.members.invalid(&member);
        }
        let asked_before = money.members.asked(&member);

        let (status, refunded) = money.refund(&refund_id, &decrease).await;
        money.members.recover(&member);

        assert_eq!(status, StatusCode::OK, "{refunded}");
        assert_eq!(
            refunded,
            json!({
                "moneyChangingRequestId": refund_id,
                "moneyChangingType": 1,
                "moneyChangingResultStatus": 1,
                "amount": 2000,
            })
        );
        assert_eq!(money.members.asked(&member), asked_before);
        assert_eq!(money.balance_of(&member).await, 5000);
    }
}

#[tokio::test]
async fn an_increase_or_decrease_for_a_member_that_is_not_valid_is_refused() {
    let money = Money::start().await;
    for path in [INCREASE, DECREASE] {
        let member = money.member_with_balance(5000).await;
        money.members.invalid(&member);

        let refused = money.change(path, &new_request_id(), &member, 1000).await;
        money.members.recover(&member);

        assert_eq!(refused["moneyChangingResultStatus"], 2, "{path}");
        assert_eq!(money.balance_of(&member).await, 5000);
    }
}

#[tokio::test]
async fn an_increase_for_a_member_that_is_not_valid_opens_no_wallet() {
    let money = Money::start().await;
    let member = new_member();
    money.members.invalid(&member);

    let refused = money
        .change(INCREASE, &new_request_id(), &member, 1000)
        .await;

    assert_eq!(refused["moneyChangingResultStatus"], 2);
    let (status, wallets) = money
        .post_json(
            "/money/member-money",
            &json!({ "targetMembershipIds": [member] }).to_string(),
        )
        .await;
    assert_eq!((status, wallets), (StatusCode::OK, json!([])));
}

#[tokio::test]
async fn refuses_a_refund_that_does_not_name_a_decrease_that_succeeded() {
    let money = Money::start().await;
    for refunded in ["unknown", "increase", "refused decrease"] {
        let member = money.member_with_balance(1000).await;
        let refunded_id = new_request_id();
        match refunded {
            "increase" => money.applied(INCREASE, &refunded_id, &member, 500).await,
            "refused decrease" => {
                money.change(DECREASE, &refunded_id, &member, 5000).await;
            }
            _ => {}
        }
        let before = money.balance_of(&member).await;
        let refund_id = new_request_id();

        let ((status, body), logs) = logged(money.refund(&refund_id, &refunded_id)).await;

        assert_eq!(status, StatusCode::CONFLICT, "{refunded} {body}");
        assert_eq!(
            body,
            json!({
                "error": "NOT_REFUNDABLE",
                "message": "The refundedRequestId names no decrease that succeeded and is not refunded under another requestId, so nothing changed.",
                "reason": if refunded == "refused decrease" { "DECREASE_NOT_APPLIED" } else { "NO_DECREASE" },
            }),
            "{refunded}"
        );
        assert!(
            logs.text().lines().any(|line| line.contains("INFO")
                && line.contains(
                    "A refund is refused because it names no decrease that can still be refunded"
                )
                && line.contains(&refund_id)
                && line.contains(&refunded_id)),
            "{}",
            logs.text()
        );
        assert_eq!(money.balance_of(&member).await, before);
        assert_eq!(
            money
                .count(
                    "SELECT count(*) FROM wallet_change WHERE request_id = $1",
                    &refund_id
                )
                .await,
            0
        );
    }
}

#[tokio::test]
async fn refuses_a_second_refund_of_the_same_decrease() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let decrease = new_request_id();
    money.applied(DECREASE, &decrease, &member, 2000).await;
    let first = new_request_id();
    let (status, _) = money.refund(&first, &decrease).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = money.refund(&new_request_id(), &decrease).await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "NOT_REFUNDABLE");
    assert_eq!(body["reason"], "ALREADY_REFUNDED");
    assert_eq!(body["refundedBy"], first.as_str());
    assert_eq!(money.balance_of(&member).await, 5000);
}

#[tokio::test]
async fn refuses_a_refund_ahead_of_the_bank_of_a_decrease_that_waits_for_no_bank_and_says_so() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let decrease = new_request_id();
    money.applied(DECREASE, &decrease, &member, 2000).await;

    let (status, body) = money
        .post_json(
            "/money/refund",
            &json!({"requestId": new_request_id(), "refundedRequestId": decrease, "aheadOfBank": true})
                .to_string(),
        )
        .await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "NOT_REFUNDABLE");
    assert_eq!(body["reason"], "NOT_WAITING_FOR_THE_BANK");
    assert_eq!(body.get("refundedBy"), None);
    assert_eq!(money.balance_of(&member).await, 3000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_copies_of_one_refund_give_the_money_back_once() {
    let money = Arc::new(Money::start().await);
    let member = money.member_with_balance(5000).await;
    let decrease = Arc::new(new_request_id());
    money.applied(DECREASE, &decrease, &member, 2000).await;
    let refund_id = Arc::new(new_request_id());

    let results = concurrently(CONCURRENT_REQUESTS, || {
        let (money, decrease, refund_id) = (money.clone(), decrease.clone(), refund_id.clone());
        async move { money.refund(&refund_id, &decrease).await }
    })
    .await;

    for result in &results {
        assert_eq!(result, &results[0]);
    }
    assert_eq!(results[0].0, StatusCode::OK);
    assert_eq!(results[0].1["moneyChangingResultStatus"], 1);
    assert_eq!(money.balance_of(&member).await, 5000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_refunds_of_one_decrease_under_different_ids_give_the_money_back_once() {
    let money = Arc::new(Money::start().await);
    let member = money.member_with_balance(5000).await;
    let decrease = Arc::new(new_request_id());
    money.applied(DECREASE, &decrease, &member, 2000).await;

    let statuses: Vec<StatusCode> = concurrently(CONCURRENT_REQUESTS, || {
        let (money, decrease) = (money.clone(), decrease.clone());
        async move { money.refund(&new_request_id(), &decrease).await.0 }
    })
    .await;

    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::OK)
            .count(),
        1
    );
    assert!(
        statuses
            .iter()
            .all(|status| [StatusCode::OK, StatusCode::CONFLICT].contains(status)),
        "{statuses:?}"
    );
    assert_eq!(money.balance_of(&member).await, 5000);
}

#[tokio::test]
async fn a_refund_an_earlier_version_stored_as_a_refused_increase_is_given_back_when_it_is_sent_as_a_refund()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let decrease = new_request_id();
    money.applied(DECREASE, &decrease, &member, 2000).await;
    let refund_id = new_request_id();
    money.members.invalid(&member);

    let refused = money.change(INCREASE, &refund_id, &member, 2000).await;
    sqlx::query("DELETE FROM ledger_command WHERE business_id = $1")
        .bind(&refund_id)
        .execute(money.owner.pool())
        .await
        .unwrap();
    let (status, refunded) = money.refund(&refund_id, &decrease).await;
    let repeated = money.refund(&refund_id, &decrease).await;
    money.members.recover(&member);

    assert_eq!(refused["moneyChangingResultStatus"], 2);
    assert_eq!(status, StatusCode::OK);
    assert_eq!(refunded["moneyChangingResultStatus"], 1);
    assert_eq!(repeated, (StatusCode::OK, refunded));
    assert_eq!(money.balance_of(&member).await, 5000);
}

#[tokio::test]
async fn a_refund_whose_request_id_names_another_change_is_refused_as_reused() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let decrease = new_request_id();
    money.applied(DECREASE, &decrease, &member, 2000).await;
    let other = new_request_id();
    money.applied(INCREASE, &other, &member, 700).await;

    let (status, body) = money.refund(&other, &decrease).await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "REQUEST_ID_REUSED");
    assert_eq!(money.balance_of(&member).await, 3700);
}

#[tokio::test]
async fn refuses_a_refund_without_a_usable_refunded_request_id() {
    let money = Money::start().await;

    for refunded in [r#""refundedRequestId":"has spaces""#, r#""other":1"#] {
        let (status, body) = money
            .post_json(
                "/money/refund",
                &format!(r#"{{"requestId":"{}",{refunded}}}"#, new_request_id()),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refunded}");
        assert_eq!(body["error"], "INVALID_REQUEST_ID", "{refunded}");
    }
    let (status, body) = money
        .post_json("/money/refund", &refund_body("bad id", &new_request_id()))
        .await;
    assert_eq!(
        (status, body["error"].clone()),
        (StatusCode::BAD_REQUEST, Value::from("INVALID_REQUEST_ID"))
    );
}

#[tokio::test]
async fn a_customer_does_not_top_up_or_read_another_member() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let other = money.member_with_balance(2000).await;

    let (status, body) = money
        .post_as(
            INCREASE,
            &change_body(&new_request_id(), &other, "1000"),
            &member,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "NOT_YOUR_MEMBERSHIP");

    for ids in [json!([member, other]), json!([]), json!(null)] {
        let (status, body) = money
            .post_as(
                "/money/member-money",
                &json!({ "targetMembershipIds": ids }).to_string(),
                &member,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{ids}");
        assert_eq!(body["error"], "NOT_YOUR_MEMBERSHIP");
    }

    let (status, wallets) = money
        .post_as(
            "/money/member-money",
            &json!({ "targetMembershipIds": [member] }).to_string(),
            &member,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(wallets[0]["membershipId"], member.as_str());
    assert_eq!(wallets[0]["balance"], 1000);
    assert!(wallets[0]["memberMoneyId"].is_string());
    assert_eq!(money.balance_of(&other).await, 2000);
}

#[tokio::test]
async fn a_decrease_is_no_business_of_the_customer_site_check() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;

    let (status, body) = money
        .post_as(
            DECREASE,
            &change_body(&new_request_id(), &member, "100"),
            &new_member(),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(money.balance_of(&member).await, 900);
}

#[tokio::test]
async fn reads_wallets_by_member_numbers() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;

    let (status, wallets) = money
        .post_json(
            "/money/member-money",
            &json!({ "targetMembershipIds": [member, new_member()] }).to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(wallets.as_array().unwrap().len(), 1);

    let (status, wallets) = money
        .post_json("/money/member-money", r#"{"targetMembershipIds":[]}"#)
        .await;
    assert_eq!((status, wallets), (StatusCode::OK, json!([])));
}

#[tokio::test]
async fn creating_member_money_opens_a_wallet_once_with_a_generated_aggregate() {
    let money = Money::start().await;
    let member = new_member();

    for _ in 0..2 {
        let (status, body) = money
            .post_json(
                "/money/create-member-money",
                &json!({ "membershipId": member }).to_string(),
            )
            .await;
        assert_eq!((status, body), (StatusCode::OK, Value::Null));
    }

    let aggregates: Vec<String> = sqlx::query_scalar(
        "SELECT aggregate_identifier FROM wallet WHERE membership_id = $1::bigint",
    )
    .bind(&member)
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(aggregates.len(), 1);
    assert_eq!(aggregates[0].len(), 36, "{aggregates:?}");
    assert_eq!(money.balance_of(&member).await, 0);
}

#[tokio::test]
async fn a_bare_json_string_names_the_member_whose_wallet_is_opened() {
    let money = Money::start().await;
    let member = new_member();

    let (status, _) = money
        .post_json("/money/create-member-money", &json!(member).to_string())
        .await;
    let (refused, _) = money
        .post_json("/money/create-member-money", &json!(12).to_string())
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(money.balance_of(&member).await, 0);
    assert_eq!(refused, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn creating_member_money_links_an_aggregate_to_the_wallet_a_top_up_opened_and_keeps_it() {
    let money = Money::start().await;
    let member = new_member();
    money
        .applied(INCREASE, &new_request_id(), &member, 700)
        .await;
    let aggregate = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT aggregate_identifier FROM wallet WHERE membership_id = $1::bigint",
        )
        .bind(&member)
        .fetch_one(money.database.pool())
        .await
        .unwrap()
    };
    assert_eq!(aggregate().await, "");

    let body = json!({ "membershipId": member }).to_string();
    money.post_json("/money/create-member-money", &body).await;
    let linked = aggregate().await;
    money.post_json("/money/create-member-money", &body).await;

    assert_eq!(linked.len(), 36);
    assert_eq!(aggregate().await, linked);
    assert_eq!(money.balance_of(&member).await, 700);
}

#[tokio::test]
async fn a_change_holds_no_transaction_while_membership_service_checks_the_member() {
    let money = Money::start().await;
    for path in [INCREASE, DECREASE] {
        let member = money.member_with_balance(5000).await;
        let request_id = new_request_id();

        let (_, held) = money
            .transactions_held_while_membership_service_answers(
                &member,
                money.post_json(path, &change_body(&request_id, &member, "1000")),
            )
            .await;

        assert_eq!(held, Vec::<String>::new(), "{path}");
        let answered = money.change(path, &request_id, &member, 1000).await;
        assert_eq!(answered["moneyChangingResultStatus"], 1, "{path}");
    }
}

async fn wallets(money: &Money) -> i64 {
    money
        .count(
            "SELECT count(*) FROM wallet WHERE membership_id <> $1::bigint",
            "0",
        )
        .await
}

#[tokio::test]
async fn refuses_a_wallet_for_a_member_number_that_is_not_one_and_opens_none() {
    let money = Money::start().await;
    let before = wallets(&money).await;

    for body in [
        r#"{"membershipId":"x"}"#,
        r#"{}"#,
        r#"{"membershipId":null}"#,
        r#"{"membershipId":"99999999999999999999"}"#,
        r#"{"membershipId":"-5"}"#,
        r#"{"membershipId":"+8"}"#,
        r#""x""#,
        r#""""#,
        r#"" 43 ""#,
        r#""null""#,
        r#""-44""#,
    ] {
        let (status, answer) = money.post_json("/money/create-member-money", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(answer["error"], "INVALID_MEMBERSHIP_ID", "{body} {answer}");
    }

    assert_eq!(wallets(&money).await, before);
}

#[tokio::test]
async fn refuses_to_read_the_wallets_of_member_numbers_that_are_not_ones() {
    let money = Money::start().await;

    for body in [
        r#"{"targetMembershipIds":["x"]}"#,
        r#"{"targetMembershipIds":null}"#,
        r#"{}"#,
        r#"{"targetMembershipIds":[null]}"#,
        r#"{"targetMembershipIds":["1","+1"]}"#,
    ] {
        let (status, answer) = money.post_json("/money/member-money", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(answer["error"], "INVALID_MEMBERSHIP_ID", "{body} {answer}");
    }
}

#[tokio::test]
async fn the_same_request_that_comes_late_answers_what_was_stored_whatever_the_member_is_now() {
    let money = Money::start().await;
    for path in [INCREASE, DECREASE] {
        let was_valid = money.member_with_balance(5000).await;
        let was_not_valid = money.member_with_balance(5000).await;
        let (applied_id, refused_id) = (new_request_id(), new_request_id());
        let applied = money.change(path, &applied_id, &was_valid, 1000).await;
        money.members.invalid(&was_not_valid);
        let refused = money.change(path, &refused_id, &was_not_valid, 1000).await;
        let balance = money.balance_of(&was_valid).await;
        let changes = (
            recorded_changes_of(&money, &was_valid).await,
            recorded_changes_of(&money, &was_not_valid).await,
        );

        money.members.invalid(&was_valid);
        money.members.recover(&was_not_valid);
        let asked = (
            money.members.asked(&was_valid),
            money.members.asked(&was_not_valid),
        );
        let applied_late = money.change(path, &applied_id, &was_valid, 1000).await;
        let refused_late = money.change(path, &refused_id, &was_not_valid, 1000).await;

        assert_eq!(applied["moneyChangingResultStatus"], 1, "{path}");
        assert_eq!(refused["moneyChangingResultStatus"], 2, "{path}");
        assert_eq!(applied_late, applied, "{path}");
        assert_eq!(refused_late, refused, "{path}");
        assert_eq!(
            (
                money.members.asked(&was_valid),
                money.members.asked(&was_not_valid)
            ),
            asked,
            "{path}"
        );
        assert_eq!(money.balance_of(&was_valid).await, balance, "{path}");
        assert_eq!(money.balance_of(&was_not_valid).await, 5000, "{path}");
        assert_eq!(
            (
                recorded_changes_of(&money, &was_valid).await,
                recorded_changes_of(&money, &was_not_valid).await,
            ),
            changes,
            "{path}"
        );
        money.members.recover(&was_valid);
    }
}
