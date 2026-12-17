mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use std::sync::Arc;
use support::{Money, new_member, new_request_id};
use tokio::sync::Barrier;

const CALLER: &str = "payment-service";
const KIM: &str = "operator-kim";
const HOLDS_AT_ONCE: usize = 12;

type RecountRow = (Option<i64>, Option<i64>, String, String);

struct Paid {
    payment_id: String,
    debit: String,
    payer: String,
    merchant: String,
}

async fn paid(money: &Money, price: i64, fee: i64) -> Paid {
    let payment_id = new_member();
    let debit = format!("payment-{payment_id}-decrease");
    let payer = money.member_with_balance(price).await;
    let merchant = new_member();
    money
        .pay(&debit, &payer, &merchant, price, &fee.to_string())
        .await;
    Paid {
        payment_id,
        debit,
        payer,
        merchant,
    }
}

fn hold_of(key: &str, merchant: &str, amount: i64) -> Value {
    json!({
        "holdKey": key,
        "accountType": "MERCHANT_PAYABLES",
        "accountOwner": merchant,
        "amount": amount,
        "expiresInSeconds": 600,
    })
}

fn hold_request(money: &Money, path: &str, body: Option<&Value>) -> reqwest::RequestBuilder {
    let request = money
        .client()
        .post(format!("{}{path}", money.service))
        .header("x-jaypay-service", CALLER);
    match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(body.to_string()),
        None => request,
    }
}

async fn held(money: &Money, body: &Value) -> (StatusCode, Value) {
    money
        .send(hold_request(money, "/ledger/holds", Some(body)))
        .await
}

async fn ended(money: &Money, key: &str, how: &str) -> (StatusCode, Value) {
    money
        .send(hold_request(
            money,
            &format!("/ledger/holds/{key}/{how}"),
            None,
        ))
        .await
}

async fn by_staff(money: &Money, path: &str, body: Value) -> (StatusCode, Value) {
    money
        .send(
            money
                .client()
                .post(format!("{}{path}", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-staff", KIM)
                .body(body.to_string()),
        )
        .await
}

async fn payout(money: &Money, paid: &Paid, amount: i64, fee: i64) -> (StatusCode, Value) {
    money
        .post_json(
            "/ledger/payouts",
            &json!({
                "paymentId": paid.payment_id,
                "debitRequestId": paid.debit,
                "merchantId": paid.merchant,
                "amount": amount,
                "fee": fee,
            })
            .to_string(),
        )
        .await
}

async fn refund(money: &Money, paid: &Paid, id: i64, amount: i64, fee: i64) -> (StatusCode, Value) {
    money
        .post_json(
            "/ledger/refunds",
            &json!({
                "paymentId": paid.payment_id,
                "refundId": id.to_string(),
                "debitRequestId": paid.debit,
                "payerId": paid.payer,
                "merchantId": paid.merchant,
                "amount": amount,
                "fee": fee,
            })
            .to_string(),
        )
        .await
}

async fn row_of(money: &Money, merchant: &str) -> (i64, i64) {
    sqlx::query_as(
        "SELECT booked, reserved FROM account_balance \
         WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
    )
    .bind(merchant)
    .fetch_one(money.database.pool())
    .await
    .unwrap()
}

async fn past_its_time(money: &Money, key: &str) {
    sqlx::query(
        "UPDATE ledger_hold SET expires_at = opened_at - interval '1 day' WHERE hold_key = $1",
    )
    .bind(key)
    .execute(money.database.pool())
    .await
    .unwrap();
}

async fn nothing_differs(money: &Money) {
    let found = money.reconciliation().await;
    for count in [
        "difference",
        "unbalancedEntries",
        "mismatchedWalletCount",
        "mismatchedAccountBalanceCount",
        "mismatchedReservedCount",
    ] {
        assert_eq!(found[count], 0, "{count} of {found}");
    }
}

#[tokio::test]
async fn a_hold_on_what_a_merchant_is_owed_sets_it_aside_and_a_payout_or_a_refund_takes_only_the_rest()
 {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    let key = new_request_id();

    let (opened, hold) = held(&money, &hold_of(&key, &paid.merchant, 5000)).await;
    let (again, same) = held(&money, &hold_of(&key, &paid.merchant, 5000)).await;
    let (over, not_enough) = held(&money, &hold_of(&new_request_id(), &paid.merchant, 4701)).await;
    let (whole, payout_refused) = payout(&money, &paid, 9700, 300).await;
    let (all_back, refund_refused) = refund(&money, &paid, 1, 10000, 300).await;
    let (reversed, reversal_refused) = money.refund(&new_request_id(), &paid.debit).await;
    let (adjusted, adjustment_refused) = by_staff(
        &money,
        "/ledger/adjustments",
        json!({
            "lines": [
                {"accountType": "MERCHANT_PAYABLES", "accountOwner": paid.merchant, "amount": 4701},
                {"accountType": "ADJUSTMENTS", "accountOwner": "", "amount": -4701},
            ],
            "incident": "INC-63",
            "reasonCode": "SYSTEM_FAULT",
            "reason": "A line was written twice",
            "reference": "ticket 63",
        }),
    )
    .await;
    let (part, refunded) = refund(&money, &paid, 2, 4000, 120).await;

    assert_eq!(opened, StatusCode::OK, "{hold}");
    assert_eq!(hold["accountType"], "MERCHANT_PAYABLES");
    assert_eq!(hold["status"], "OPEN");
    assert_eq!(again, StatusCode::OK, "{same}");
    assert_eq!(over, StatusCode::CONFLICT, "{not_enough}");
    assert_eq!(not_enough["error"], "NOT_ENOUGH_AVAILABLE");
    assert_eq!(whole, StatusCode::CONFLICT, "{payout_refused}");
    assert_eq!(payout_refused["error"], "MERCHANT_MONEY_HELD");
    assert_eq!(all_back, StatusCode::CONFLICT, "{refund_refused}");
    assert_eq!(refund_refused["error"], "MERCHANT_MONEY_HELD");
    assert_eq!(reversed, StatusCode::CONFLICT, "{reversal_refused}");
    assert_eq!(reversal_refused["error"], "MERCHANT_MONEY_HELD");
    assert_eq!(adjusted, StatusCode::CONFLICT, "{adjustment_refused}");
    assert_eq!(adjustment_refused["error"], "MERCHANT_MONEY_HELD");
    assert_eq!(part, StatusCode::OK, "{refunded}");
    assert_eq!(row_of(&money, &paid.merchant).await, (5820, 5000));
    assert_eq!(money.balance_of(&paid.payer).await, 4000);
    nothing_differs(&money).await;

    let (released, _) = ended(&money, &key, "release").await;
    let (left, recorded) = payout(&money, &paid, 5820, 180).await;

    assert_eq!(released, StatusCode::OK);
    assert_eq!(left, StatusCode::OK, "{recorded}");
    assert_eq!(row_of(&money, &paid.merchant).await, (0, 0));
    nothing_differs(&money).await;
}

#[tokio::test]
async fn a_hold_on_what_a_merchant_is_owed_is_not_captured_and_names_no_account_to_credit() {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    let key = new_request_id();
    let mut with_lines = hold_of(&new_request_id(), &paid.merchant, 1000);
    with_lines["counterLines"] = json!([{"accountType": "FEE_REVENUE", "amount": 1000}]);
    let (opened, _) = held(&money, &hold_of(&key, &paid.merchant, 5000)).await;
    assert_eq!(opened, StatusCode::OK);

    let (captured, refused) = ended(&money, &key, "capture").await;
    let (named, invalid) = held(&money, &with_lines).await;
    let (unknown, nothing) = held(&money, &hold_of(&new_request_id(), &new_member(), 1)).await;

    assert_eq!(captured, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "HOLD_NOT_CAPTURABLE");
    assert_eq!(named, StatusCode::BAD_REQUEST, "{invalid}");
    assert_eq!(invalid["error"], "INVALID_HOLD");
    assert_eq!(unknown, StatusCode::CONFLICT, "{nothing}");
    assert_eq!(nothing["error"], "NOT_ENOUGH_AVAILABLE");
    assert_eq!(row_of(&money, &paid.merchant).await, (9700, 5000));
    let status: String = sqlx::query_scalar("SELECT status FROM ledger_hold WHERE hold_key = $1")
        .bind(&key)
        .fetch_one(money.database.pool())
        .await
        .unwrap();
    assert_eq!(status, "OPEN");
    nothing_differs(&money).await;
}

#[tokio::test]
async fn a_hold_on_what_a_merchant_is_owed_expires_and_is_released_by_staff_once_it_is_past_its_time()
 {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    let (expiring, by_hand) = (new_request_id(), new_request_id());
    for key in [&expiring, &by_hand] {
        let (opened, hold) = held(&money, &hold_of(key, &paid.merchant, 3000)).await;
        assert_eq!(opened, StatusCode::OK, "{hold}");
    }
    assert_eq!(row_of(&money, &paid.merchant).await, (9700, 6000));
    let listed = |kind: &'static str| {
        let (money, merchant) = (&money, paid.merchant.clone());
        async move {
            let (status, holds) = money
                .get(&format!(
                    "/ledger/open-holds?accountOwner={merchant}&accountType={kind}"
                ))
                .await;
            assert_eq!(status, StatusCode::OK, "{holds}");
            holds["holds"].as_array().unwrap().len()
        }
    };
    assert_eq!(
        (listed("MERCHANT_PAYABLES").await, listed("WALLET").await),
        (2, 0)
    );
    let (other, _) = money.get("/ledger/open-holds?accountType=BANK").await;
    assert_eq!(other, StatusCode::BAD_REQUEST);
    let (in_dollars, not_different) = by_staff(
        &money,
        "/ledger/account-balances/recount",
        json!({
            "accountType": "MERCHANT_PAYABLES",
            "accountOwner": paid.merchant,
            "currency": "USD",
            "reasonCode": "SYSTEM_FAULT",
            "reason": "Another currency",
        }),
    )
    .await;
    assert_eq!(in_dollars, StatusCode::CONFLICT, "{not_different}");
    assert_eq!(not_different["error"], "ACCOUNT_BALANCE_NOT_DIFFERENT");

    past_its_time(&money, &by_hand).await;
    let (released, hold) = by_staff(
        &money,
        &format!("/ledger/open-holds/{by_hand}/release"),
        json!({"reasonCode": "SYSTEM_FAULT", "reason": "The worker is stopped", "reference": "INC-61"}),
    )
    .await;
    past_its_time(&money, &expiring).await;
    let round = money_service::expire_holds_past_their_time(money.database.pool())
        .await
        .unwrap();

    assert_eq!(released, StatusCode::OK, "{hold}");
    assert_eq!((round.expired, round.not_expired), (1, 0));
    assert_eq!(row_of(&money, &paid.merchant).await, (9700, 0));
    let (whole, recorded) = payout(&money, &paid, 9700, 300).await;
    assert_eq!(whole, StatusCode::OK, "{recorded}");
    nothing_differs(&money).await;
}

#[tokio::test]
async fn what_a_merchant_account_reserves_other_than_its_open_holds_is_reported_and_counted_again_once()
 {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    let (opened, _) = held(&money, &hold_of(&new_request_id(), &paid.merchant, 2000)).await;
    assert_eq!(opened, StatusCode::OK);
    sqlx::query(
        "UPDATE account_balance SET reserved = 2500 \
         WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
    )
    .bind(&paid.merchant)
    .execute(money.database.pool())
    .await
    .unwrap();
    let recount = || {
        json!({
            "accountType": "MERCHANT_PAYABLES",
            "accountOwner": paid.merchant,
            "reasonCode": "SYSTEM_FAULT",
            "reason": "A row was changed by hand",
            "reference": "INC-62",
        })
    };

    let found = money.reconciliation().await;
    let (counted, answer) = by_staff(&money, "/ledger/account-balances/recount", recount()).await;
    let (again, refused) = by_staff(&money, "/ledger/account-balances/recount", recount()).await;

    assert_eq!(found["mismatchedAccountBalanceCount"], 1, "{found}");
    let reported = &found["mismatchedAccountBalances"][0];
    assert_eq!(reported["accountOwner"], paid.merchant.as_str(), "{found}");
    assert_eq!(
        (&reported["booked"], &reported["ledgerBalance"]),
        (&json!(9700), &json!(9700))
    );
    assert_eq!(
        (&reported["reserved"], &reported["openHolds"]),
        (&json!(2500), &json!(2000))
    );
    assert_eq!(counted, StatusCode::OK, "{answer}");
    assert_eq!(
        (&answer["reservedBefore"], &answer["reservedAfter"]),
        (&json!(2500), &json!(2000))
    );
    assert_eq!(again, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "ACCOUNT_BALANCE_NOT_DIFFERENT");
    assert_eq!(row_of(&money, &paid.merchant).await, (9700, 2000));
    let rows: Vec<RecountRow> = sqlx::query_as(
        "SELECT reserved_before, reserved_after, staff, reason_code FROM account_balance_recount \
         WHERE account_owner = $1",
    )
    .bind(&paid.merchant)
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        rows,
        [(
            Some(2500),
            Some(2000),
            KIM.to_owned(),
            "SYSTEM_FAULT".to_owned()
        )]
    );
    nothing_differs(&money).await;
}

#[tokio::test]
async fn holds_and_a_payout_at_the_same_time_never_set_aside_or_take_more_than_the_merchant_is_owed()
 {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    let payout_body = json!({
        "paymentId": paid.payment_id,
        "debitRequestId": paid.debit,
        "merchantId": paid.merchant,
        "amount": 9700,
        "fee": 300,
    });
    let mut requests: Vec<reqwest::RequestBuilder> = (0..HOLDS_AT_ONCE)
        .map(|_| {
            hold_request(
                &money,
                "/ledger/holds",
                Some(&hold_of(&new_request_id(), &paid.merchant, 3000)),
            )
        })
        .collect();
    requests.push(
        money
            .client()
            .post(format!("{}/ledger/payouts", money.service))
            .header("content-type", "application/json")
            .body(payout_body.to_string()),
    );
    let start = Arc::new(Barrier::new(requests.len()));
    let tasks: Vec<_> = requests
        .into_iter()
        .map(|request| {
            let start = start.clone();
            tokio::spawn(async move {
                start.wait().await;
                request.send().await.unwrap().status()
            })
        })
        .collect();

    let mut answers = Vec::new();
    for task in tasks {
        answers.push(task.await.unwrap());
    }
    let paid_out = answers.pop().unwrap();

    let opened = answers
        .iter()
        .filter(|status| **status == StatusCode::OK)
        .count() as i64;
    let (booked, reserved) = row_of(&money, &paid.merchant).await;
    assert!(
        answers
            .iter()
            .all(|status| [StatusCode::OK, StatusCode::CONFLICT].contains(status)),
        "{answers:?}"
    );
    assert_eq!(reserved, opened * 3000);
    assert!(reserved <= booked, "{reserved} of {booked}");
    if paid_out == StatusCode::OK {
        assert_eq!((booked, opened), (0, 0));
    } else {
        assert_eq!(paid_out, StatusCode::CONFLICT);
        assert_eq!((booked, opened), (9700, 3));
    }
    nothing_differs(&money).await;
}

#[tokio::test]
async fn an_adjustment_sent_again_under_its_request_id_with_a_larger_amount_counts_that_amount_toward_the_day()
 {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    let request_id = new_request_id();
    let adjustment = |line: Value, amount: i64| {
        json!({
            "requestId": request_id,
            "lines": [line, {"accountType": "ADJUSTMENTS", "accountOwner": "", "amount": -amount}],
            "incident": "INC-714",
            "reasonCode": "SYSTEM_FAULT",
            "reason": "A line was written twice",
            "reference": "ticket 714",
        })
    };

    let (opened, hold) = held(&money, &hold_of(&new_request_id(), &paid.merchant, 5000)).await;
    assert_eq!(opened, StatusCode::OK, "{hold}");
    let (refused, held_money) = by_staff(
        &money,
        "/ledger/adjustments",
        adjustment(
            json!({"accountType": "MERCHANT_PAYABLES", "accountOwner": paid.merchant, "amount": 4701}),
            4701,
        ),
    )
    .await;
    assert_eq!(refused, StatusCode::CONFLICT, "{held_money}");
    assert_eq!(held_money["error"], "MERCHANT_MONEY_HELD");
    let (recorded, adjusted) = by_staff(
        &money,
        "/ledger/adjustments",
        json!({
            "requestId": request_id,
            "lines": [
                {"accountType": "ADJUSTMENTS", "accountOwner": "", "amount": 90000},
                {"accountType": "MERCHANT_PAYABLES", "accountOwner": paid.merchant, "amount": -90000},
            ],
            "incident": "INC-714",
            "reasonCode": "SYSTEM_FAULT",
            "reason": "A line was written twice",
            "reference": "ticket 714",
        }),
    )
    .await;
    assert_eq!(recorded, StatusCode::CREATED, "{adjusted}");

    let counted: i64 =
        sqlx::query_scalar("SELECT sum(amount)::bigint FROM staff_alone_action WHERE subject = $1")
            .bind(format!("money:adjustment:{request_id}"))
            .fetch_one(money.database.pool())
            .await
            .unwrap();
    assert_eq!(counted, 90000);
}
