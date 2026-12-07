mod support;

use reqwest::StatusCode;
use serde_json::json;
use support::{Money, change_body, new_member, new_request_id};

fn counted(metrics: &str, request: &str, answer: &str) -> u64 {
    let series =
        format!("jaypay_repeated_requests_total{{request=\"{request}\",answer=\"{answer}\"}} ");
    metrics
        .lines()
        .find_map(|line| line.strip_prefix(&series))
        .map_or(0, |value| value.parse().unwrap())
}

async fn answers(money: &Money, path: &str, body: &str) -> StatusCode {
    money.post_json(path, body).await.0
}

#[tokio::test]
async fn counts_a_change_sent_again_as_the_same_request_and_one_with_other_content_as_refused() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let increase = new_request_id();
    let decrease = new_request_id();
    let void = new_request_id();
    let void_of_a_decrease = new_request_id();

    for (path, request_id, other_amount) in [
        ("/money/increase", &increase, "301"),
        ("/money/decrease", &decrease, "302"),
        ("/money/increase/void", &void, "303"),
        ("/money/decrease/void", &void_of_a_decrease, "305"),
    ] {
        let body = change_body(request_id, &member, "300");
        assert_eq!(answers(&money, path, &body).await, StatusCode::OK, "{path}");
        assert_eq!(answers(&money, path, &body).await, StatusCode::OK, "{path}");
        assert_eq!(
            answers(
                &money,
                path,
                &change_body(request_id, &member, other_amount)
            )
            .await,
            StatusCode::CONFLICT,
            "{path}"
        );
    }
    let recharge_body = change_body(&increase, &member, "300");
    assert_eq!(
        answers(&money, "/money/increase-eda", &recharge_body).await,
        StatusCode::OK
    );
    assert_eq!(
        answers(
            &money,
            "/money/increase-eda",
            &change_body(&increase, &member, "304")
        )
        .await,
        StatusCode::CONFLICT
    );

    let metrics = money.metrics().await;
    for request in [
        "INCREASE",
        "DECREASE",
        "INCREASE_VOID",
        "DECREASE_VOID",
        "RECHARGE",
    ] {
        assert_eq!(
            counted(&metrics, request, "SAME_REQUEST"),
            1,
            "{request} {metrics}"
        );
        assert_eq!(
            counted(&metrics, request, "OTHER_CONTENT"),
            1,
            "{request} {metrics}"
        );
    }
}

#[tokio::test]
async fn counts_a_refund_sent_again_as_the_same_request_and_one_naming_another_decrease_as_refused()
{
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let refunded = new_request_id();
    let other = new_request_id();
    money
        .applied("/money/decrease", &refunded, &member, 1000)
        .await;
    money
        .applied("/money/decrease", &other, &member, 2000)
        .await;
    let refund = new_request_id();

    assert_eq!(money.refund(&refund, &refunded).await.0, StatusCode::OK);
    assert_eq!(money.refund(&refund, &refunded).await.0, StatusCode::OK);
    assert_eq!(money.refund(&refund, &other).await.0, StatusCode::CONFLICT);

    let metrics = money.metrics().await;
    assert_eq!(counted(&metrics, "REFUND", "SAME_REQUEST"), 1, "{metrics}");
    assert_eq!(counted(&metrics, "REFUND", "OTHER_CONTENT"), 1, "{metrics}");
}

#[tokio::test]
async fn counts_a_payout_and_the_confirmations_sent_again() {
    let money = Money::start().await;
    let payer = money.member_with_balance(10000).await;
    let merchant = new_member();
    let debit = new_request_id();
    money.pay(&debit, &payer, &merchant, 3000, "90").await;
    let payment_id = new_member();
    let payout = |amount: i64| {
        json!({
            "paymentId": payment_id,
            "debitRequestId": debit,
            "merchantId": merchant,
            "amount": amount
        })
        .to_string()
    };
    let transfer = new_request_id();
    let transfer_body = format!(
        r#"{{"requestId":"{transfer}","targetMembershipId":"{payer}","amount":500,"bankTransfer":true}}"#
    );
    let confirm_payout = json!({ "paymentId": payment_id }).to_string();
    let confirm_transfer = json!({ "requestId": transfer }).to_string();

    assert_eq!(
        answers(&money, "/ledger/payouts", &payout(2910)).await,
        StatusCode::OK
    );
    assert_eq!(
        answers(&money, "/ledger/payouts", &payout(2910)).await,
        StatusCode::OK
    );
    assert_eq!(
        answers(&money, "/ledger/payouts", &payout(2900)).await,
        StatusCode::CONFLICT
    );
    assert_eq!(
        answers(&money, "/money/decrease", &transfer_body).await,
        StatusCode::OK
    );
    for (path, body) in [
        ("/ledger/payouts/confirm", &confirm_payout),
        ("/ledger/payouts/confirm", &confirm_payout),
        ("/ledger/transfers/confirm", &confirm_transfer),
        ("/ledger/transfers/confirm", &confirm_transfer),
    ] {
        assert_eq!(answers(&money, path, body).await, StatusCode::OK, "{path}");
    }

    let metrics = money.metrics().await;
    assert_eq!(counted(&metrics, "PAYOUT", "SAME_REQUEST"), 1, "{metrics}");
    assert_eq!(counted(&metrics, "PAYOUT", "OTHER_CONTENT"), 1, "{metrics}");
    for request in ["PAYOUT_CONFIRMATION", "TRANSFER_CONFIRMATION"] {
        assert_eq!(
            counted(&metrics, request, "SAME_REQUEST"),
            1,
            "{request} {metrics}"
        );
        assert_eq!(
            counted(&metrics, request, "OTHER_CONTENT"),
            0,
            "{request} {metrics}"
        );
    }
}
