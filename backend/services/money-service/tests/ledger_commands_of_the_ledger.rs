mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member, new_request_id};

const CALLER: &str = "payment-service";
const KIM: &str = "operator-kim";

type Command = (Option<String>, String, String, Vec<String>);

async fn commands(money: &Money, operation: &str, business_id: &str) -> Vec<Command> {
    sqlx::query_as(
        "SELECT caller, operation, result, entry_keys FROM ledger_command \
         WHERE scope = $1 AND business_id = $2",
    )
    .bind(operation)
    .bind(business_id)
    .fetch_all(money.database.pool())
    .await
    .unwrap()
}

async fn entries(money: &Money, keys: &[String]) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM ledger_entry WHERE entry_key = ANY($1)")
        .bind(keys)
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

async fn sent(money: &Money, header: (&str, &str), path: &str, body: Value) -> (StatusCode, Value) {
    money
        .send(
            money
                .client()
                .post(format!("{}{path}", money.service))
                .header("content-type", "application/json")
                .header(header.0, header.1)
                .body(body.to_string()),
        )
        .await
}

async fn by_a_service(money: &Money, path: &str, body: &Value) -> (StatusCode, Value) {
    sent(money, ("x-jaypay-service", CALLER), path, body.clone()).await
}

async fn by_staff(money: &Money, path: &str, body: &Value) -> (StatusCode, Value) {
    sent(money, ("x-jaypay-staff", KIM), path, body.clone()).await
}

struct Paid {
    payment_id: String,
    debit: String,
    payer: String,
    merchant: String,
}

async fn paid(money: &Money) -> Paid {
    let payment_id = new_member();
    let debit = format!("payment-{payment_id}-decrease");
    let payer = money.member_with_balance(3000).await;
    let merchant = new_member();
    money.pay(&debit, &payer, &merchant, 3000, "90").await;
    Paid {
        payment_id,
        debit,
        payer,
        merchant,
    }
}

fn payout_of(paid: &Paid, fee: i64) -> Value {
    json!({"paymentId": paid.payment_id, "debitRequestId": paid.debit, "merchantId": paid.merchant, "amount": 2910, "fee": fee})
}

fn answered_again(first: &(StatusCode, Value)) -> (StatusCode, Value) {
    let mut again = first.clone();
    if again.1.get("recorded").is_some() {
        again.1["recorded"] = json!("BEFORE");
    }
    again
}

async fn recorded_once(
    money: &Money,
    path: &str,
    body: &Value,
    operation: &str,
    business_id: &str,
    result: &str,
) {
    let first = by_a_service(money, path, body).await;
    assert_eq!(first.0, StatusCode::OK, "{operation} {}", first.1);
    let again = by_a_service(money, path, body).await;
    assert_eq!(answered_again(&first), again, "{operation}");
    let recorded = commands(money, operation, business_id).await;
    assert_eq!(recorded.len(), 1, "{operation}");
    let (caller, named, outcome, keys) = &recorded[0];
    assert_eq!(caller.as_deref(), Some(CALLER), "{operation}");
    assert_eq!(named, operation);
    assert_eq!(outcome, result, "{operation}");
    assert_eq!(keys.len(), 1, "{operation}");
    assert_eq!(entries(money, keys).await, 1, "{operation}");
}

#[tokio::test]
async fn a_payout_its_confirmation_and_a_refund_of_a_payment_each_leave_one_record() {
    let money = Money::start().await;
    let paid_out = paid(&money).await;
    let refunded = paid(&money).await;
    let refund = json!({
        "paymentId": refunded.payment_id,
        "refundId": "1",
        "debitRequestId": refunded.debit,
        "payerId": refunded.payer,
        "merchantId": refunded.merchant,
        "amount": 1000,
        "fee": 30,
    });

    recorded_once(
        &money,
        "/ledger/payouts",
        &payout_of(&paid_out, 90),
        "PAYOUT",
        &paid_out.payment_id,
        "RECORDED",
    )
    .await;
    recorded_once(
        &money,
        "/ledger/payouts/confirm",
        &json!({"paymentId": paid_out.payment_id}),
        "PAYOUT_CONFIRMATION",
        &paid_out.payment_id,
        "CONFIRMED",
    )
    .await;
    recorded_once(
        &money,
        "/ledger/refunds",
        &refund,
        "PAYMENT_REFUND",
        &format!("refund:{}:1", refunded.payment_id),
        "RECORDED",
    )
    .await;
}

#[tokio::test]
async fn a_payout_sent_again_for_another_debit_is_refused_and_its_record_stays() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let other = Paid {
        payment_id: paid.payment_id.clone(),
        debit: format!("payment-{}-decrease", new_member()),
        payer: paid.payer.clone(),
        merchant: paid.merchant.clone(),
    };
    money
        .pay(
            &other.debit,
            &money.member_with_balance(3000).await,
            &paid.merchant,
            3000,
            "90",
        )
        .await;
    let (status, first) = by_a_service(&money, "/ledger/payouts", &payout_of(&paid, 90)).await;
    assert_eq!(status, StatusCode::OK, "{first}");

    let (status, refused) = by_a_service(&money, "/ledger/payouts", &payout_of(&other, 90)).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_RECORDED_OTHERWISE");
    assert_eq!(commands(&money, "PAYOUT", &paid.payment_id).await.len(), 1);
    let again = by_a_service(&money, "/ledger/payouts", &payout_of(&paid, 5)).await;
    assert_eq!(again, answered_again(&(StatusCode::OK, first)));
}

#[tokio::test]
async fn a_payout_recorded_before_the_command_record_is_answered_as_it_was() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let first = by_a_service(&money, "/ledger/payouts", &payout_of(&paid, 90)).await;
    sqlx::query("DELETE FROM ledger_command")
        .execute(money.owner.pool())
        .await
        .unwrap();

    let again = by_a_service(&money, "/ledger/payouts", &payout_of(&paid, 90)).await;

    assert_eq!(first.0, StatusCode::OK);
    assert_eq!(first.1["recorded"], "NOW");
    assert_eq!(answered_again(&first), again);
    assert!(
        commands(&money, "PAYOUT", &paid.payment_id)
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn the_confirmation_of_a_transfer_and_the_answer_of_the_bank_to_a_claim_are_recorded() {
    let money = Money::start().await;
    let sender = money.member_with_balance(5000).await;
    let transfer = |request_id: &str| json!({"requestId": request_id, "targetMembershipId": sender, "amount": 1000, "bankTransfer": true});
    let confirmed = new_request_id();
    let claimed = new_request_id();
    for request_id in [&confirmed, &claimed] {
        let (status, body) = by_a_service(&money, "/money/decrease", &transfer(request_id)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, body) = by_a_service(
        &money,
        "/money/refund",
        &json!({"requestId": new_request_id(), "refundedRequestId": claimed, "aheadOfBank": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    recorded_once(
        &money,
        "/ledger/transfers/confirm",
        &json!({"requestId": confirmed}),
        "TRANSFER_CONFIRMATION",
        &confirmed,
        "CONFIRMED",
    )
    .await;
    let answer = json!({"requestId": claimed, "bankPaid": false});
    let (status, body) = by_staff(&money, "/ledger/bank-claims/answer", &answer).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    by_staff(&money, "/ledger/bank-claims/answer", &answer).await;

    let answered = commands(&money, "BANK_CLAIM_ANSWER", &claimed).await;
    assert_eq!(answered.len(), 1);
    assert_eq!(answered[0].2, "SETTLED");
    assert_eq!(entries(&money, &answered[0].3).await, 1);
}

#[tokio::test]
async fn a_second_transfer_of_a_payout_and_its_recovery_are_recorded_and_another_payload_is_refused()
 {
    let money = Money::start().await;
    let paid = paid(&money).await;
    for (path, body) in [
        ("/ledger/payouts", payout_of(&paid, 90)),
        (
            "/ledger/payouts/confirm",
            json!({"paymentId": paid.payment_id}),
        ),
    ] {
        let (status, body) = by_a_service(&money, path, &body).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let transfer = format!("payout-{}", new_request_id());
    let twice = |amount: i64| json!({"requestId": transfer, "paymentId": paid.payment_id, "merchantId": paid.merchant, "amount": amount});

    let (status, first) = by_staff(&money, "/ledger/bank-claims/paid-twice", &twice(2910)).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let (status, refused) = by_staff(&money, "/ledger/bank-claims/paid-twice", &twice(2909)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REQUEST_ID_REUSED");
    let (status, recovered) = by_staff(
        &money,
        "/ledger/bank-claims/recover",
        &json!({
            "requestId": transfer,
            "staff": KIM,
            "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
            "reason": "The merchant sent the second payout back",
            "reference": "BANK-STATEMENT-1209"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{recovered}");

    let claim = commands(&money, "BANK_CLAIM_PAID_TWICE", &transfer).await;
    assert_eq!(claim.len(), 1);
    assert_eq!(claim[0].2, "RECOVERABLE");
    assert_eq!(entries(&money, &claim[0].3).await, 1);
    let recovery = commands(&money, "BANK_CLAIM_RECOVERY", &transfer).await;
    assert_eq!(recovery.len(), 1);
    assert_eq!(recovery[0].0.as_deref(), Some("staff:operator-kim"));
    assert_eq!(recovery[0].2, "RECOVERED");
    assert_eq!(entries(&money, &recovery[0].3).await, 1);
}

#[tokio::test]
async fn an_adjustment_and_the_settlement_of_a_direct_top_up_are_recorded_with_the_staff_member() {
    let money = Money::start().await;
    let member = money.member_with_balance(700).await;
    let (status, adjusted) = by_staff(
        &money,
        "/ledger/adjustment-requests",
        &json!({
            "requestId": support::new_request_id(),
            "lines": [
                {"accountType": "ADJUSTMENTS", "accountOwner": "", "amount": 100},
                {"accountType": "WALLET", "accountOwner": member, "amount": -100},
            ],
            "incident": "INC-7",
            "reasonCode": "SYSTEM_FAULT",
            "reason": "The wallet row was changed by hand",
            "reference": "ticket 7",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{adjusted}");
    let (_, open) = money.get("/ledger/clearing/direct-top-ups").await;
    let request_id = open[0]["requestId"].as_str().unwrap().to_owned();
    let (status, settled) = by_staff(
        &money,
        &format!("/ledger/clearing/direct-top-ups/{request_id}/settle"),
        &json!({
            "outcome": "RECEIVED_BY_THE_BANK",
            "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
            "reason": "The statement of the bank shows the deposit",
            "reference": "statement 2026-12-09 line 4",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settled}");

    for (operation, key) in [
        ("ADJUSTMENT", adjusted["entryKey"].as_str().unwrap()),
        (
            "DIRECT_TOP_UP_SETTLEMENT",
            settled["entryKey"].as_str().unwrap(),
        ),
    ] {
        let recorded = commands(&money, operation, key).await;
        assert_eq!(recorded.len(), 1, "{operation}");
        assert_eq!(
            recorded[0],
            (
                Some("staff:operator-kim".to_owned()),
                operation.to_owned(),
                "RECORDED".to_owned(),
                vec![key.to_owned()]
            )
        );
    }
}

async fn checked(money: &Money, scope: &str, business_id: &str) -> Option<Value> {
    sqlx::query_scalar("SELECT checked FROM ledger_command WHERE scope = $1 AND business_id = $2")
        .bind(scope)
        .bind(business_id)
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_payout_keeps_the_fee_it_was_checked_with_and_a_repeat_with_another_fee_does_not_change_it()
 {
    let money = Money::start().await;
    let paid = paid(&money).await;

    let (status, first) = by_a_service(&money, "/ledger/payouts", &payout_of(&paid, 90)).await;
    let again = by_a_service(&money, "/ledger/payouts", &payout_of(&paid, 5)).await;
    let (asked, answer) = money
        .send(
            money
                .client()
                .get(format!(
                    "{}/ledger/commands/PAYOUT/{}",
                    money.service, paid.payment_id
                ))
                .header("x-jaypay-service", CALLER),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(again, answered_again(&(StatusCode::OK, first)));
    assert_eq!(
        checked(&money, "PAYOUT", &paid.payment_id).await,
        Some(json!({"fee": 90}))
    );
    assert_eq!(asked, StatusCode::OK, "{answer}");
    assert_eq!(answer["checked"], json!({"fee": 90}), "{answer}");
}

#[tokio::test]
async fn debit_snapshot_excludes_an_adjustment_with_payment_lines_only_when_linked() {
    let money = Money::start().await;
    let payer = money.member_with_balance(700).await;
    let (status, adjusted) = by_staff(
        &money,
        "/ledger/adjustment-requests",
        &json!({
            "requestId": new_request_id(),
            "lines": [
                {"accountType": "WALLET", "accountOwner": payer, "amount": 100},
                {"accountType": "MERCHANT_PAYABLES", "accountOwner": new_member(), "amount": -97},
                {"accountType": "FEE_REVENUE", "accountOwner": "", "amount": -3},
            ],
            "incident": "INC-8",
            "reasonCode": "SYSTEM_FAULT",
            "reason": "The merchant credit was missing",
            "reference": "ticket 8",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{adjusted}");
    let key = adjusted["entryKey"].as_str().unwrap();
    let read = money_service::adapter::debit_snapshot::capture(&money.database, 1, 1)
        .await
        .unwrap();
    assert!(read.debits.is_empty());
    let changed = sqlx::query("UPDATE ledger_command SET entry_keys = ARRAY['other'] WHERE scope = 'ADJUSTMENT' AND business_id = $1")
        .bind(key)
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    assert!(
        money_service::adapter::debit_snapshot::capture(&money.database, 2, 1)
            .await
            .is_err()
    );
}
