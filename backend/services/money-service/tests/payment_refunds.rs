mod support;

use std::sync::Arc;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, assert_refused, concurrently, new_member, new_request_id};

const REFUNDS: &str = "/ledger/refund-decisions";
const CONCURRENT_REQUESTS: usize = 16;
const PAYMENTS_PAID_OUT_AND_REFUNDED_TOGETHER: usize = 20;
const PAYOUT: &str = "payout";
const REFUND: &str = "refund";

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

fn refund_body(paid: &Paid, refund_id: i64, amount: i64, fee: i64) -> String {
    json!({
        "paymentId": paid.payment_id,
        "refundId": refund_id.to_string(),
        "debitRequestId": paid.debit,
        "payerId": paid.payer,
        "merchantId": paid.merchant,
        "amount": amount,
        "fee": fee,
    })
    .to_string()
}

async fn refund(money: &Money, paid: &Paid, refund_id: i64, amount: i64, fee: i64) -> Value {
    let (status, body) = money
        .post_json(REFUNDS, &refund_body(paid, refund_id, amount, fee))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn payables_of(money: &Money, merchant: &str) -> i64 {
    money
        .count(
            "SELECT coalesce(-sum(amount), 0)::bigint FROM ledger_line WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
            merchant,
        )
        .await
}

async fn fee_of_the_payment(money: &Money, paid: &Paid) -> i64 {
    money
        .count(
            "SELECT coalesce(-sum(line.amount), 0)::bigint FROM ledger_line line \
             WHERE line.account_type = 'FEE_REVENUE' AND (line.entry_key = $1 \
             OR line.entry_key IN (SELECT entry_key FROM payment_refund WHERE debit_request_id = $1))",
            &paid.debit,
        )
        .await
}

async fn entries_of(money: &Money, paid: &Paid) -> i64 {
    money
        .count(
            "SELECT count(*) FROM ledger_entry WHERE entry_key LIKE 'refund:' || $1 || ':%'",
            &paid.payment_id,
        )
        .await
}

#[tokio::test]
async fn a_refund_moves_money_back_from_the_payables_and_the_fee_revenue_to_the_wallet_of_the_payer()
 {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    let before = money.reconciliation().await;

    let recorded = refund(&money, &paid, 1, 4000, 120).await;

    assert_eq!(
        recorded,
        json!({
            "paymentId": paid.payment_id,
            "refundId": "1",
            "entryKey": format!("refund:{}:1", paid.payment_id),
            "amount": 4000,
            "fee": 120,
            "afterPayout": false,
        })
    );
    let after = money.reconciliation().await;
    let moved = |pointer: &str| {
        after.pointer(pointer).unwrap().as_i64().unwrap()
            - before.pointer(pointer).unwrap().as_i64().unwrap()
    };
    assert_eq!(moved("/wallets"), 4000);
    assert_eq!(moved("/walletBalances"), 4000);
    assert_eq!(moved("/merchantPayables"), -3880);
    assert_eq!(moved("/feeRevenue"), -120);
    assert_eq!(moved("/bank"), 0);
    assert_eq!(after["difference"], 0);
    assert_eq!(after["unbalancedEntries"], 0);
    assert_eq!(money.balance_of(&paid.payer).await, 4000);
    let lines: Vec<String> = sqlx::query_scalar(
        "SELECT account_type || ' ' || account_owner || ' ' || amount FROM ledger_line WHERE entry_key = $1 ORDER BY line_id",
    )
    .bind(format!("refund:{}:1", paid.payment_id))
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        lines,
        [
            format!("MERCHANT_PAYABLES {} 3880", paid.merchant),
            "FEE_REVENUE  120".to_owned(),
            format!("WALLET {} -4000", paid.payer),
        ]
    );
}

#[tokio::test]
async fn refunding_the_whole_payment_leaves_nothing_owed_to_the_merchant_and_no_fee() {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 333).await;

    refund(&money, &paid, 1, 3000, 99).await;
    refund(&money, &paid, 2, 7000, 234).await;

    assert_eq!(payables_of(&money, &paid.merchant).await, 0);
    assert_eq!(fee_of_the_payment(&money, &paid).await, 0);
    assert_eq!(money.balance_of(&paid.payer).await, 10000);
    assert_eq!(entries_of(&money, &paid).await, 2);
    assert_eq!(money.reconciliation().await["difference"], 0);
}

#[tokio::test]
async fn the_same_refund_sent_again_answers_the_same_and_writes_nothing() {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    let first = refund(&money, &paid, 7, 1000, 30).await;

    let again = refund(&money, &paid, 7, 1000, 30).await;

    assert_eq!(again, first);
    assert_eq!(money.balance_of(&paid.payer).await, 1000);
    assert_eq!(entries_of(&money, &paid).await, 1);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM outlast_event WHERE event_type = 'wallet-refunded' AND stream_id = $1",
                &paid.payer
            )
            .await,
        1
    );
}

#[tokio::test]
async fn refuses_a_refund_the_debit_of_its_payment_does_not_back_and_writes_nothing() {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    refund(&money, &paid, 1, 9000, 270).await;
    let before = money.reconciliation().await;
    let other = |change: &dyn Fn(&mut Value)| {
        let mut body: Value = serde_json::from_str(&refund_body(&paid, 2, 500, 15)).unwrap();
        change(&mut body);
        body.to_string()
    };

    for (body, error, message) in [
        (
            refund_body(&paid, 2, 1001, 0),
            "REFUND_OVER_THE_PAYMENT",
            "The refunds of this payment would give back more than its debit took, so the refund was not recorded.",
        ),
        (
            refund_body(&paid, 2, 1000, 31),
            "REFUND_OVER_THE_FEE",
            "The refunds of this payment would give back more fee than its debit took, so the refund was not recorded.",
        ),
        (
            refund_body(&paid, 2, 1000, 29),
            "REFUND_OVER_THE_PAYMENT",
            "The refunds of this payment would give back more than its debit took, so the refund was not recorded.",
        ),
        (
            other(&|body| body["payerId"] = json!(new_member())),
            "PAYMENT_DEBIT_OF_ANOTHER_PAYER",
            "The debit under this debitRequestId took the money of another member, so the refund was not recorded.",
        ),
        (
            other(&|body| body["merchantId"] = json!(new_member())),
            "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
            "The debit under this debitRequestId paid another merchant, so the refund was not recorded.",
        ),
        (
            other(&|body| body["debitRequestId"] = json!(new_request_id())),
            "PAYMENT_DEBIT_NOT_IN_LEDGER",
            "The ledger holds no debit of a payment under this debitRequestId, so the refund was not recorded.",
        ),
        (
            other(&|body| body["refundId"] = json!("1")),
            "REFUND_RECORDED_OTHERWISE",
            "The refund of this paymentId and refundId was already recorded with other fields.",
        ),
    ] {
        let (status, refused) = money.post_json(REFUNDS, &body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{error} {refused}");
        assert_refused(&refused, error, message);
    }

    let after = money.reconciliation().await;
    assert_eq!(after["wallets"], before["wallets"]);
    assert_eq!(after["merchantPayables"], before["merchantPayables"]);
    assert_eq!(after["feeRevenue"], before["feeRevenue"]);
    assert_eq!(entries_of(&money, &paid).await, 1);
}

#[tokio::test]
async fn a_payout_after_a_refund_takes_only_what_is_left_of_the_payment_and_its_fee() {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    refund(&money, &paid, 1, 4000, 120).await;
    let payout = |amount: i64, fee: i64| {
        json!({
            "paymentId": paid.payment_id,
            "debitRequestId": paid.debit,
            "merchantId": paid.merchant,
            "amount": amount,
            "fee": fee,
        })
        .to_string()
    };

    let (whole, refused) = money.post_json("/ledger/payouts", &payout(9700, 300)).await;
    let (left, recorded) = money.post_json("/ledger/payouts", &payout(5820, 180)).await;

    assert_eq!(whole, StatusCode::CONFLICT);
    assert_eq!(refused["error"], "PAYOUT_QUOTE_STALE");
    assert_eq!(left, StatusCode::OK, "{recorded}");
    assert_eq!(payables_of(&money, &paid.merchant).await, 0);
}

#[tokio::test]
async fn a_member_who_can_no_longer_receive_gets_no_refund_and_nothing_changes() {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    money.members.invalid(&paid.payer);

    let (status, refused) = money
        .post_json(REFUNDS, &refund_body(&paid, 1, 1000, 30))
        .await;
    money.members.recover(&paid.payer);
    money.members.unanswered(&paid.payer);
    let (unanswered, unconfirmed) = money
        .post_json(REFUNDS, &refund_body(&paid, 1, 1000, 30))
        .await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_refused(
        &refused,
        "NO_WALLET_TO_RECEIVE",
        "The member who paid cannot receive money any more, so the refund was not recorded.",
    );
    assert_eq!(unanswered, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(unconfirmed["error"], "MEMBERSHIP_NOT_CONFIRMED");
    assert_eq!(entries_of(&money, &paid).await, 0);
    assert_eq!(money.balance_of(&paid.payer).await, 0);
}

#[tokio::test]
async fn a_payment_refunded_in_part_is_not_refunded_whole_and_one_refunded_whole_is_not_refunded_in_part()
 {
    let money = Money::start().await;
    let in_part = paid(&money, 10000, 300).await;
    let whole = paid(&money, 10000, 300).await;
    refund(&money, &in_part, 1, 1000, 30).await;
    let (status, _) = money.refund(&new_request_id(), &whole.debit).await;
    assert_eq!(status, StatusCode::OK);

    let (not_whole, refused_whole) = money.refund(&new_request_id(), &in_part.debit).await;
    let (not_in_part, refused_in_part) = money
        .post_json(REFUNDS, &refund_body(&whole, 1, 1000, 30))
        .await;

    assert_eq!(not_whole, StatusCode::CONFLICT);
    assert_eq!(refused_whole["error"], "NOT_REFUNDABLE");
    assert_eq!(refused_whole["reason"], "REFUNDED_IN_PART");
    assert_eq!(not_in_part, StatusCode::CONFLICT);
    assert_refused(
        &refused_in_part,
        "PAYMENT_REFUNDED_OTHERWISE",
        "The debit of this payment was given back whole through /money/refund, so the refund was not recorded.",
    );
    assert_eq!(money.balance_of(&in_part.payer).await, 1000);
    assert_eq!(money.balance_of(&whole.payer).await, 10000);
}

#[tokio::test]
async fn concurrent_refunds_of_one_payment_never_give_back_more_than_it_took() {
    let money = Arc::new(Money::start().await);
    let paid = Arc::new(paid(&money, 10000, 300).await);

    let answers = concurrently(CONCURRENT_REQUESTS, {
        let ids = Arc::new(std::sync::atomic::AtomicI64::new(0));
        let (money, paid) = (money.clone(), paid.clone());
        move || {
            let (money, paid, ids) = (money.clone(), paid.clone(), ids.clone());
            async move {
                let id = ids.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                money
                    .post_json(REFUNDS, &refund_body(&paid, id, 3000, 90))
                    .await
                    .0
            }
        }
    })
    .await;

    assert_eq!(
        answers
            .iter()
            .filter(|status| **status == StatusCode::OK)
            .count(),
        3
    );
    assert!(
        answers
            .iter()
            .all(|status| [StatusCode::OK, StatusCode::CONFLICT].contains(status))
    );
    assert_eq!(money.balance_of(&paid.payer).await, 9000);
    assert_eq!(entries_of(&money, &paid).await, 3);
}

#[tokio::test]
async fn concurrent_copies_of_one_refund_record_it_once() {
    let money = Arc::new(Money::start().await);
    let paid = Arc::new(paid(&money, 10000, 300).await);

    let answers = concurrently(CONCURRENT_REQUESTS, {
        let (money, paid) = (money.clone(), paid.clone());
        move || {
            let (money, paid) = (money.clone(), paid.clone());
            async move {
                money
                    .post_json(REFUNDS, &refund_body(&paid, 1, 3000, 90))
                    .await
                    .0
            }
        }
    })
    .await;

    assert!(answers.iter().all(|status| *status == StatusCode::OK));
    assert_eq!(money.balance_of(&paid.payer).await, 3000);
    assert_eq!(entries_of(&money, &paid).await, 1);
}

#[tokio::test]
async fn refuses_a_refund_without_its_fields_and_changes_nothing() {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    let without = |field: &str, value: Value| {
        let mut body: Value = serde_json::from_str(&refund_body(&paid, 1, 1000, 30)).unwrap();
        body[field] = value;
        body.to_string()
    };

    for (body, error) in [
        (without("paymentId", json!("x")), "INVALID_PAYMENT_ID"),
        (without("refundId", Value::Null), "INVALID_REFUND_ID"),
        (without("debitRequestId", json!("")), "INVALID_REQUEST_ID"),
        (without("payerId", json!("a")), "INVALID_MEMBERSHIP_ID"),
        (without("merchantId", Value::Null), "INVALID_MEMBERSHIP_ID"),
        (without("amount", json!(0)), "INVALID_AMOUNT"),
        (without("fee", json!(1001)), "INVALID_FEE"),
        (without("fee", Value::Null), "INVALID_FEE"),
    ] {
        let (status, refused) = money.post_json(REFUNDS, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(refused["error"], error, "{body}");
    }
    assert_eq!(entries_of(&money, &paid).await, 0);
}

fn payout_body(paid: &Paid, amount: i64, fee: i64, offset: Option<i64>) -> String {
    let mut body = json!({
        "paymentId": paid.payment_id,
        "debitRequestId": paid.debit,
        "merchantId": paid.merchant,
        "amount": amount,
        "fee": fee,
    });
    if let Some(offset) = offset {
        body["offset"] = json!(offset);
    }
    body.to_string()
}

async fn paid_out(money: &Money, paid: &Paid, amount: i64, fee: i64, offset: Option<i64>) {
    let (status, body) = money
        .post_json("/ledger/payouts", &payout_body(paid, amount, fee, offset))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn after_payout(paid: &Paid, refund_id: i64, amount: i64, fee: i64) -> String {
    let mut body: Value = serde_json::from_str(&refund_body(paid, refund_id, amount, fee)).unwrap();
    body["afterPayout"] = json!(true);
    body.to_string()
}

async fn receivable_of(money: &Money, merchant: &str) -> i64 {
    money
        .count(
            "SELECT coalesce(sum(amount), 0)::bigint FROM ledger_line WHERE account_type = 'MERCHANT_RECEIVABLES' AND account_owner = $1",
            merchant,
        )
        .await
}

async fn lines_of(money: &Money, key: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT account_type || ' ' || account_owner || ' ' || amount FROM ledger_line WHERE entry_key = $1 ORDER BY line_id",
    )
    .bind(key)
    .fetch_all(money.database.pool())
    .await
    .unwrap()
}

async fn another_sale(money: &Money, of: &Paid, price: i64, fee: i64) -> Paid {
    let payment_id = new_member();
    let debit = format!("payment-{payment_id}-decrease");
    let payer = money.member_with_balance(price).await;
    money
        .pay(&debit, &payer, &of.merchant, price, &fee.to_string())
        .await;
    Paid {
        payment_id,
        debit,
        payer,
        merchant: of.merchant.clone(),
    }
}

#[tokio::test]
async fn a_refund_after_the_payout_is_held_as_a_receivable_from_the_merchant() {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    paid_out(&money, &paid, 9700, 300, None).await;
    let before = money.reconciliation().await;

    let (status, recorded) = money
        .post_json(REFUNDS, &after_payout(&paid, 1, 4000, 120))
        .await;

    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(
        lines_of(&money, &format!("refund:{}:1", paid.payment_id)).await,
        [
            format!("MERCHANT_RECEIVABLES {} 3880", paid.merchant),
            "FEE_REVENUE  120".to_owned(),
            format!("WALLET {} -4000", paid.payer),
        ]
    );
    let after = money.reconciliation().await;
    let moved = |pointer: &str| {
        after.pointer(pointer).unwrap().as_i64().unwrap()
            - before.pointer(pointer).unwrap().as_i64().unwrap()
    };
    assert_eq!(moved("/merchantReceivables"), 3880);
    assert_eq!(moved("/merchantPayables"), 0);
    assert_eq!(moved("/wallets"), 4000);
    assert_eq!(after["difference"], 0);
    assert_eq!(receivable_of(&money, &paid.merchant).await, 3880);
    assert_eq!(money.balance_of(&paid.payer).await, 4000);
    let (_, page) = money
        .get(&format!("/ledger/merchants?upTo={}", paid.payment_id))
        .await;
    assert_eq!(page["merchants"][0]["receivable"], 3880);
    assert_eq!(page["merchants"][0]["refunds"], 1);
    assert_eq!(page["merchants"][0]["confirmedPayouts"], 0);
    assert_eq!(page["merchants"][0]["openPayouts"], 9700);
}

#[tokio::test]
async fn refunds_before_and_after_the_payout_of_one_payment_never_give_back_more_than_the_payment()
{
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;

    let (early, before) = money
        .post_json(REFUNDS, &after_payout(&paid, 1, 4000, 120))
        .await;
    paid_out(&money, &paid, 5820, 180, None).await;
    let (over, refused) = money
        .post_json(REFUNDS, &refund_body(&paid, 2, 6001, 180))
        .await;
    let (rest, after) = money
        .post_json(REFUNDS, &refund_body(&paid, 3, 6000, 180))
        .await;

    assert_eq!(early, StatusCode::OK, "{before}");
    assert_eq!(before["afterPayout"], false, "{before}");
    assert_eq!(over, StatusCode::CONFLICT);
    assert_eq!(refused["error"], "REFUND_OVER_THE_PAYMENT");
    assert_eq!(rest, StatusCode::OK, "{after}");
    assert_eq!(after["afterPayout"], true, "{after}");
    assert_eq!(receivable_of(&money, &paid.merchant).await, 5820);
    assert_eq!(payables_of(&money, &paid.merchant).await, 0);
    assert_eq!(money.balance_of(&paid.payer).await, 10000);
    assert_eq!(money.reconciliation().await["difference"], 0);
}

#[tokio::test]
async fn a_payout_keeps_back_what_the_merchant_owes_and_sends_only_the_rest() {
    let money = Money::start().await;
    let first = paid(&money, 10000, 300).await;
    paid_out(&money, &first, 9700, 300, None).await;
    money
        .post_json(REFUNDS, &after_payout(&first, 1, 4000, 120))
        .await;
    let second = another_sale(&money, &first, 10000, 300).await;

    paid_out(&money, &second, 9700, 300, Some(3880)).await;
    let (confirmed, _) = money
        .post_json(
            "/ledger/payouts/confirm",
            &json!({ "paymentId": second.payment_id }).to_string(),
        )
        .await;

    assert_eq!(confirmed, StatusCode::OK);
    let key = format!("payout:{}", second.payment_id);
    assert_eq!(
        lines_of(&money, &key).await,
        [
            format!("MERCHANT_PAYABLES {} 9700", second.merchant),
            format!("BANK_TRANSFER_CLEARING {key} -5820"),
            format!("MERCHANT_RECEIVABLES {} -3880", second.merchant),
        ]
    );
    assert_eq!(receivable_of(&money, &first.merchant).await, 0);
    assert_eq!(payables_of(&money, &first.merchant).await, 0);
    let (_, page) = money.get("/ledger/merchants").await;
    let merchant = page["merchants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|merchant| merchant["merchantId"] == second.merchant.as_str())
        .unwrap()
        .clone();
    let page = json!({ "merchants": [merchant] });
    assert_eq!(page["merchants"][0]["receivable"], 0);
    assert_eq!(page["merchants"][0]["openPayouts"], 9700);
    assert_eq!(page["merchants"][0]["confirmedPayouts"], 5820);
    assert_eq!(money.reconciliation().await["difference"], 0);
}

#[tokio::test]
async fn refuses_to_keep_back_more_than_the_merchant_owes_or_more_than_the_payout() {
    let money = Money::start().await;
    let first = paid(&money, 10000, 300).await;
    paid_out(&money, &first, 9700, 300, None).await;
    money
        .post_json(REFUNDS, &after_payout(&first, 1, 4000, 120))
        .await;
    let second = another_sale(&money, &first, 1000, 30).await;

    let (over_the_payout, refused) = money
        .post_json("/ledger/payouts", &payout_body(&second, 970, 30, Some(971)))
        .await;
    let (below_zero, invalid) = money
        .post_json("/ledger/payouts", &payout_body(&second, 970, 30, Some(-1)))
        .await;
    let third = another_sale(&money, &first, 10000, 300).await;
    let (owed, too_much) = money
        .post_json(
            "/ledger/payouts",
            &payout_body(&third, 9700, 300, Some(3881)),
        )
        .await;

    assert_eq!(over_the_payout, StatusCode::BAD_REQUEST);
    assert_eq!(refused["error"], "INVALID_OFFSET");
    assert_eq!(below_zero, StatusCode::BAD_REQUEST);
    assert_eq!(invalid["error"], "INVALID_OFFSET");
    assert_eq!(owed, StatusCode::CONFLICT);
    assert_refused(
        &too_much,
        "OFFSET_OVER_THE_RECEIVABLE",
        "The merchant owes less than the offset, so the payout was not recorded.",
    );
    assert_eq!(receivable_of(&money, &first.merchant).await, 3880);
    assert_eq!(payables_of(&money, &first.merchant).await, 10670);
}

#[tokio::test]
async fn concurrent_payouts_of_one_merchant_never_keep_back_more_than_it_owes() {
    let money = Arc::new(Money::start().await);
    let first = paid(&money, 10000, 300).await;
    paid_out(&money, &first, 9700, 300, None).await;
    money
        .post_json(REFUNDS, &after_payout(&first, 1, 4000, 120))
        .await;
    let mut sales = Vec::new();
    for _ in 0..CONCURRENT_REQUESTS {
        sales.push(another_sale(&money, &first, 10000, 300).await);
    }
    let sales = Arc::new(std::sync::Mutex::new(sales));

    let answers = concurrently(CONCURRENT_REQUESTS, {
        let (money, sales) = (money.clone(), sales.clone());
        move || {
            let (money, sales) = (money.clone(), sales.clone());
            async move {
                let sale = sales.lock().unwrap().pop().unwrap();
                money
                    .post_json(
                        "/ledger/payouts",
                        &payout_body(&sale, 9700, 300, Some(3880)),
                    )
                    .await
                    .0
            }
        }
    })
    .await;

    assert_eq!(
        answers
            .iter()
            .filter(|status| **status == StatusCode::OK)
            .count(),
        1
    );
    assert_eq!(receivable_of(&money, &first.merchant).await, 0);
    assert_eq!(money.reconciliation().await["difference"], 0);
}

#[tokio::test]
async fn a_payout_and_a_refund_of_one_payment_sent_together_never_pay_the_merchant_more_than_it_is_owed()
 {
    let money = Arc::new(Money::start().await);

    for round in 0..PAYMENTS_PAID_OUT_AND_REFUNDED_TOGETHER {
        let paid = Arc::new(paid(&money, 10000, 300).await);
        let turn = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let answers = concurrently(2, {
            let (money, paid) = (money.clone(), paid.clone());
            move || {
                let (money, paid, turn) = (money.clone(), paid.clone(), turn.clone());
                async move {
                    if turn.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                        let (status, _) = money
                            .post_json("/ledger/payouts", &payout_body(&paid, 9700, 300, None))
                            .await;
                        (PAYOUT, status)
                    } else {
                        let (status, _) = money
                            .post_json(REFUNDS, &refund_body(&paid, 1, 10000, 300))
                            .await;
                        (REFUND, status)
                    }
                }
            }
        })
        .await;

        let refunded = money.balance_of(&paid.payer).await;
        let sent_to_the_bank = money
            .count(
                "SELECT coalesce(-sum(amount), 0)::bigint FROM ledger_line \
                 WHERE account_type = 'BANK_TRANSFER_CLEARING' AND entry_key = 'payout:' || $1",
                &paid.payment_id,
            )
            .await;
        let row = money
            .count(
                "SELECT booked FROM account_balance \
                 WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
                &paid.merchant,
            )
            .await;
        let receivable = receivable_of(&money, &paid.merchant).await;
        assert!(
            answers.contains(&(REFUND, StatusCode::OK)),
            "round {round}: {answers:?}"
        );
        assert!(
            answers.contains(&(PAYOUT, StatusCode::OK))
                || answers.contains(&(PAYOUT, StatusCode::CONFLICT)),
            "round {round}: {answers:?}"
        );
        assert_eq!(
            payables_of(&money, &paid.merchant).await,
            0,
            "round {round}"
        );
        assert_eq!(row, 0, "round {round}");
        assert_eq!(refunded, 10000, "round {round}");
        assert_eq!(
            sent_to_the_bank,
            if answers.contains(&(PAYOUT, StatusCode::OK)) {
                9700
            } else {
                0
            },
            "round {round}: {answers:?}"
        );
        assert_eq!(receivable, sent_to_the_bank, "round {round}: {answers:?}");
    }
    assert_eq!(
        money.reconciliation().await["mismatchedAccountBalanceCount"],
        0
    );
}

#[tokio::test]
async fn the_ledger_of_each_merchant_counts_its_refunds() {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;
    refund(&money, &paid, 1, 4000, 120).await;
    refund(&money, &paid, 2, 1000, 30).await;

    let (status, page) = money
        .get(&format!("/ledger/merchants?upTo={}", paid.payment_id))
        .await;

    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["merchants"][0]["merchantId"], paid.merchant);
    assert_eq!(page["merchants"][0]["payables"], 4850);
    assert_eq!(page["merchants"][0]["refunds"], 2);
}

#[tokio::test]
async fn a_refund_holds_no_transaction_while_membership_service_checks_the_payer() {
    let money = Money::start().await;
    let paid = paid(&money, 10000, 300).await;

    let (_, held) = money
        .transactions_held_while_membership_service_answers(
            &paid.payer,
            money.post_json(REFUNDS, &refund_body(&paid, 1, 1000, 30)),
        )
        .await;

    assert_eq!(held, Vec::<String>::new());
    let (status, recorded) = money
        .post_json(REFUNDS, &refund_body(&paid, 1, 1000, 30))
        .await;
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(money.balance_of(&paid.payer).await, 1000);
}

async fn receivables_report(money: &Money) -> Vec<(String, i64, i64, i64, i64)> {
    let mut snapshot = money.database.pool().begin().await.unwrap();
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *snapshot)
        .await
        .unwrap();
    let rows = sqlx::query_as(include_str!(
        "../../../../docs/runbooks/merchant-receivables.sql"
    ))
    .fetch_all(&mut *snapshot)
    .await
    .unwrap();
    snapshot.commit().await.unwrap();
    rows
}

#[tokio::test]
async fn the_receivables_report_counts_posted_offsets_once_until_the_whole_share_is_offset() {
    let money = Money::start().await;
    let first = paid(&money, 10000, 300).await;
    paid_out(&money, &first, 9700, 300, None).await;
    assert!(receivables_report(&money).await.is_empty());

    for _ in 0..2 {
        refund(&money, &first, 1, 4000, 120).await;
    }
    assert_eq!(
        receivables_report(&money).await,
        [(first.merchant.clone(), 3880, 0, 3880, 0)]
    );

    let second = another_sale(&money, &first, 1000, 30).await;
    for _ in 0..2 {
        paid_out(&money, &second, 970, 30, Some(970)).await;
    }
    assert_eq!(
        receivables_report(&money).await,
        [(first.merchant.clone(), 3880, 970, 2910, 0)]
    );

    let third = another_sale(&money, &first, 5000, 150).await;
    paid_out(&money, &third, 4850, 150, Some(2910)).await;
    assert_eq!(
        receivables_report(&money).await,
        [(first.merchant, 3880, 3880, 0, 0)]
    );
}

#[tokio::test]
async fn the_receivables_report_finds_unexplained_entries_even_when_the_balance_is_zero() {
    let money = Money::start().await;
    let merchant = new_member();
    for (key, amount) in [("refund:11:1", 970_i64), ("payout:12", -970)] {
        sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
            .bind(key)
            .execute(money.database.pool())
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES \
             ($1, 'MERCHANT_RECEIVABLES', $2, $3), ($1, 'MERCHANT_PAYABLES', $2, -$3::bigint)",
        )
        .bind(key)
        .bind(&merchant)
        .bind(amount)
        .execute(money.database.pool())
        .await
        .unwrap();
    }
    assert_eq!(receivables_report(&money).await, [(merchant, 0, 0, 0, 2)]);
}
