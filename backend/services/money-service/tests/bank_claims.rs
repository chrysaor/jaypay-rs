mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member, new_request_id};

const SENT: i64 = 2_910;

async fn paid_out(money: &Money) -> (String, String) {
    let payer = money.member_with_balance(50_000).await;
    let merchant = new_member();
    let payment = "71";
    money
        .pay("payment-71-decrease", &payer, &merchant, 3_000, "90")
        .await;
    for (path, body) in [
        (
            "/ledger/payouts",
            json!({"paymentId": payment, "debitRequestId": "payment-71-decrease", "merchantId": merchant, "amount": SENT}),
        ),
        ("/ledger/payouts/confirm", json!({"paymentId": payment})),
    ] {
        let (status, body) = money.post_json(path, &body.to_string()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    (payment.to_owned(), merchant)
}

fn paid_twice(payment: &str, merchant: &str, transfer: &str, amount: i64) -> String {
    json!({"requestId": transfer, "paymentId": payment, "merchantId": merchant, "amount": amount})
        .to_string()
}

fn recovered(transfer: &str, staff: &str) -> String {
    json!({
        "requestId": transfer,
        "staff": staff,
        "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
        "reason": "The merchant sent the second payout back",
        "reference": "BANK-STATEMENT-1209"
    })
    .to_string()
}

fn claims(reconciled: &Value) -> (i64, i64, i64, i64, i64) {
    let read = |name: &str| reconciled[name].as_i64().unwrap();
    (
        read("bank"),
        read("paidAheadOfBank"),
        read("bankClaims"),
        read("bankClaimsDifference"),
        read("difference"),
    )
}

#[tokio::test]
async fn a_second_transfer_of_a_payout_is_booked_once_as_a_claim_on_the_merchant() {
    let money = Money::start().await;
    let (payment, merchant) = paid_out(&money).await;
    let transfer = format!("payout-{}", new_request_id());
    let (bank, ..) = claims(&money.reconciliation().await);

    let (status, first) = money
        .post_json(
            "/ledger/bank-claims/paid-twice",
            &paid_twice(&payment, &merchant, &transfer, SENT),
        )
        .await;
    let (_, again) = money
        .post_json(
            "/ledger/bank-claims/paid-twice",
            &paid_twice(&payment, &merchant, &transfer, SENT),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["status"], "RECOVERABLE", "{first}");
    assert_eq!(again["status"], "RECOVERABLE", "{again}");
    assert_eq!(
        claims(&money.reconciliation().await),
        (bank - SENT, SENT, SENT, 0, 0)
    );
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM bank_claim WHERE debit_request_id = $1 \
                 AND kind = 'PAYOUT_PAID_TWICE' AND merchant_id IS NOT NULL AND payment_id = '71'",
                &transfer
            )
            .await,
        1
    );
}

#[tokio::test]
async fn a_second_transfer_is_refused_for_a_payout_the_ledger_has_not_confirmed_or_for_another_amount()
 {
    let money = Money::start().await;
    let (payment, merchant) = paid_out(&money).await;
    let before = claims(&money.reconciliation().await);

    for (body, error) in [
        (
            paid_twice("72", &merchant, "payout-a", SENT),
            "PAYOUT_NOT_CONFIRMED",
        ),
        (
            paid_twice(&payment, &merchant, "payout-b", SENT + 1),
            "NOT_THE_AMOUNT_OF_THE_PAYOUT",
        ),
        (
            paid_twice(&payment, "999999", "payout-c", SENT),
            "NOT_THE_MERCHANT_OF_THE_PAYOUT",
        ),
    ] {
        let (status, refused) = money
            .post_json("/ledger/bank-claims/paid-twice", &body)
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], error, "{refused}");
    }

    assert_eq!(claims(&money.reconciliation().await), before);
}

#[tokio::test]
async fn a_claim_marked_as_recovered_books_the_money_back_once_and_keeps_who_said_so() {
    let money = Money::start().await;
    let (payment, merchant) = paid_out(&money).await;
    let transfer = format!("payout-{}", new_request_id());
    let (bank, ..) = claims(&money.reconciliation().await);
    money
        .post_json(
            "/ledger/bank-claims/paid-twice",
            &paid_twice(&payment, &merchant, &transfer, SENT),
        )
        .await;

    let (status, first) = money
        .post_json(
            "/ledger/bank-claims/recover",
            &recovered(&transfer, "operator-kim"),
        )
        .await;
    let (_, again) = money
        .post_json(
            "/ledger/bank-claims/recover",
            &recovered(&transfer, "operator-lee"),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["status"], "RECOVERED", "{first}");
    assert_eq!(again["status"], "RECOVERED", "{again}");
    assert_eq!(claims(&money.reconciliation().await), (bank, 0, 0, 0, 0));
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM review_action WHERE request_id = $1 \
                 AND action = 'RECOVER_BANK_CLAIM' AND staff = 'operator-kim' \
                 AND reference = 'BANK-STATEMENT-1209'",
                &transfer
            )
            .await,
        1
    );
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM review_action WHERE request_id = $1",
                &transfer
            )
            .await,
        1
    );
}

#[tokio::test]
async fn a_claim_the_bank_has_not_answered_or_that_is_unknown_is_not_recovered_and_evidence_is_needed()
 {
    let money = Money::start().await;
    let sender = money.member_with_balance(50_000).await;
    let debit = format!("remittance-{}-decrease", new_request_id());
    money
        .post_json(
            "/money/decrease",
            &json!({"requestId": debit, "targetMembershipId": sender, "amount": 30_000, "bankTransfer": true})
                .to_string(),
        )
        .await;
    money
        .post_json(
            "/money/refund",
            &json!({"requestId": new_request_id(), "refundedRequestId": debit, "aheadOfBank": true})
                .to_string(),
        )
        .await;
    let before = claims(&money.reconciliation().await);

    let (open, open_body) = money
        .post_json(
            "/ledger/bank-claims/recover",
            &recovered(&debit, "operator-kim"),
        )
        .await;
    let (unknown, unknown_body) = money
        .post_json(
            "/ledger/bank-claims/recover",
            &recovered("nothing", "operator-kim"),
        )
        .await;
    let (no_evidence, no_evidence_body) = money
        .post_json(
            "/ledger/bank-claims/recover",
            &json!({"requestId": debit, "staff": "operator-kim", "reasonCode": "OTHER", "reason": "x"})
                .to_string(),
        )
        .await;

    assert_eq!(open, StatusCode::CONFLICT, "{open_body}");
    assert_eq!(
        open_body["error"], "BANK_CLAIM_NOT_RECOVERABLE",
        "{open_body}"
    );
    assert_eq!(unknown, StatusCode::CONFLICT, "{unknown_body}");
    assert_eq!(unknown_body["error"], "NO_BANK_CLAIM", "{unknown_body}");
    assert_eq!(no_evidence, StatusCode::BAD_REQUEST, "{no_evidence_body}");
    assert_eq!(claims(&money.reconciliation().await), before);

    money
        .post_json(
            "/ledger/bank-claims/answer",
            &json!({"requestId": debit, "bankPaid": true}).to_string(),
        )
        .await;
    let (bank, ..) = claims(&money.reconciliation().await);
    let (status, body) = money
        .post_json(
            "/ledger/bank-claims/recover",
            &recovered(&debit, "operator-kim"),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        claims(&money.reconciliation().await),
        (bank + 30_000, 0, 0, 0, 0)
    );
}
