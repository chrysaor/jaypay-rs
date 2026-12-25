mod support;

use money_service::{domain::PaymentRefund, ledger::Command};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member};

struct Paid {
    payment_id: String,
    debit: String,
    payer: String,
    merchant: String,
}

const PRICE: i64 = 10_000;

async fn paid(money: &Money) -> Paid {
    let payment_id = new_member();
    let debit = format!("payment-{payment_id}-decrease");
    let payer = money.member_with_balance(PRICE).await;
    let merchant = new_member();
    money.pay(&debit, &payer, &merchant, PRICE, "0").await;
    Paid {
        payment_id,
        debit,
        payer,
        merchant,
    }
}

async fn payout(money: &Money, paid: &Paid, owed: i64) -> (StatusCode, Value) {
    money
        .post_json(
            "/ledger/payouts",
            &json!({
                "paymentId": paid.payment_id,
                "debitRequestId": paid.debit,
                "merchantId": paid.merchant,
                "amount": owed,
            })
            .to_string(),
        )
        .await
}

async fn refund(
    money: &Money,
    paid: &Paid,
    refund_id: i64,
    amount: i64,
    asked_after_payout: bool,
) -> (StatusCode, Value) {
    money
        .post_json(
            "/ledger/refund-decisions",
            &json!({
                "paymentId": paid.payment_id,
                "refundId": refund_id.to_string(),
                "debitRequestId": paid.debit,
                "payerId": paid.payer,
                "merchantId": paid.merchant,
                "amount": amount,
                "fee": 0,
                "afterPayout": asked_after_payout,
            })
            .to_string(),
        )
        .await
}

async fn sum_of(money: &Money, account_type: &str, merchant: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT coalesce(sum(amount), 0)::bigint FROM ledger_line \
         WHERE account_type = $1 AND account_owner = $2",
    )
    .bind(account_type)
    .bind(merchant)
    .fetch_one(money.database.pool())
    .await
    .unwrap()
}

async fn payables_of(money: &Money, merchant: &str) -> i64 {
    -sum_of(money, "MERCHANT_PAYABLES", merchant).await
}

async fn receivable_of(money: &Money, merchant: &str) -> i64 {
    sum_of(money, "MERCHANT_RECEIVABLES", merchant).await
}

async fn sent_to_the_bank(money: &Money, paid: &Paid) -> i64 {
    money
        .count(
            "SELECT coalesce(-sum(amount), 0)::bigint FROM ledger_line \
             WHERE account_type = 'BANK_TRANSFER_CLEARING' AND entry_key = 'payout:' || $1",
            &paid.payment_id,
        )
        .await
}

async fn refunds_recorded(money: &Money, paid: &Paid) -> i64 {
    money
        .count(
            "SELECT count(*) FROM payment_refund WHERE debit_request_id = $1",
            &paid.debit,
        )
        .await
}

async fn lines_unproven(money: &Money, paid: &Paid) -> i64 {
    money
        .count(
            "SELECT count(*) FROM refund_line_unproven WHERE payment_id = $1::bigint",
            &paid.payment_id,
        )
        .await
}

async fn refunds_asked_otherwise(money: &Money, paid: &Paid) -> i64 {
    money
        .count(
            "SELECT count(*) FROM payment_refund \
             WHERE debit_request_id = $1 AND asked_after_payout <> after_payout",
            &paid.debit,
        )
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_asked_as_one_after_the_payout_is_recorded_before_it_when_the_ledger_holds_no_payout()
 {
    let money = Money::start().await;
    let paid = paid(&money).await;

    let (status, recorded) = refund(&money, &paid, 1, 2_000, true).await;
    let (stale, refused) = payout(&money, &paid, PRICE).await;
    let (left, posted) = payout(&money, &paid, 8_000).await;

    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["afterPayout"], false, "{recorded}");
    assert_eq!(stale, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_QUOTE_STALE", "{refused}");
    assert_eq!(left, StatusCode::OK, "{posted}");
    assert_eq!(sent_to_the_bank(&money, &paid).await, 8_000);
    assert_eq!(payables_of(&money, &paid.merchant).await, 0);
    assert_eq!(receivable_of(&money, &paid.merchant).await, 0);
    assert_eq!(money.balance_of(&paid.payer).await, 2_000);
    assert_eq!(refunds_asked_otherwise(&money, &paid).await, 1);
    assert_eq!(money.reconciliation().await["difference"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_asked_as_one_before_the_payout_is_recorded_after_it_when_the_ledger_holds_the_payout()
 {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let (posted, payout) = payout(&money, &paid, PRICE).await;

    let (status, recorded) = refund(&money, &paid, 1, 2_000, false).await;

    assert_eq!(posted, StatusCode::OK, "{payout}");
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["afterPayout"], true, "{recorded}");
    assert_eq!(sent_to_the_bank(&money, &paid).await, PRICE);
    assert_eq!(payables_of(&money, &paid.merchant).await, 0);
    assert_eq!(receivable_of(&money, &paid.merchant).await, 2_000);
    assert_eq!(money.balance_of(&paid.payer).await, 2_000);
    assert_eq!(refunds_asked_otherwise(&money, &paid).await, 1);
    assert_eq!(money.reconciliation().await["difference"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_asked_again_with_the_other_hint_answers_the_line_it_was_recorded_with_and_gives_back_once()
 {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let (first, recorded) = refund(&money, &paid, 1, 2_000, false).await;
    let (posted, payout) = payout(&money, &paid, 8_000).await;

    let (again, repeated) = refund(&money, &paid, 1, 2_000, true).await;
    let (other, refused) = refund(&money, &paid, 1, 2_001, true).await;

    assert_eq!(first, StatusCode::OK, "{recorded}");
    assert_eq!(posted, StatusCode::OK, "{payout}");
    assert_eq!(again, StatusCode::OK, "{repeated}");
    assert_eq!(repeated["afterPayout"], false, "{repeated}");
    assert_eq!(repeated["entryKey"], recorded["entryKey"], "{repeated}");
    assert_eq!(other, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REFUND_RECORDED_OTHERWISE", "{refused}");
    assert_eq!(refunds_recorded(&money, &paid).await, 1);
    assert_eq!(money.balance_of(&paid.payer).await, 2_000);
    assert_eq!(receivable_of(&money, &paid.merchant).await, 0);
    assert_eq!(refunds_asked_otherwise(&money, &paid).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_under_the_debit_of_another_payment_is_not_recorded_and_no_line_is_guessed() {
    let money = Money::start().await;
    let (paid, other) = (paid(&money).await, paid(&money).await);
    let crossed = Paid {
        payment_id: other.payment_id.clone(),
        debit: paid.debit.clone(),
        payer: paid.payer.clone(),
        merchant: paid.merchant.clone(),
    };

    let (status, answer) = refund(&money, &crossed, 1, 2_000, false).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!(refunds_recorded(&money, &paid).await, 0);
    assert_eq!(money.balance_of(&paid.payer).await, 0);
    assert_eq!(payables_of(&money, &paid.merchant).await, PRICE);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_of_a_payment_whose_payout_stands_under_another_debit_is_not_recorded() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let (posted, payout) = payout(&money, &paid, PRICE).await;
    sqlx::query(
        "UPDATE payout_obligation SET debit_request_id = 'debit-of-nothing' WHERE payment_id = $1",
    )
    .bind(paid.payment_id.parse::<i64>().unwrap())
    .execute(money.owner.pool())
    .await
    .unwrap();

    let (status, answer) = refund(&money, &paid, 1, 2_000, true).await;

    assert_eq!(posted, StatusCode::OK, "{payout}");
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!(refunds_recorded(&money, &paid).await, 0);
    assert_eq!(money.balance_of(&paid.payer).await, 0);
    assert_eq!(receivable_of(&money, &paid.merchant).await, 0);
    assert_eq!(lines_unproven(&money, &paid).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_of_a_payout_of_an_earlier_release_is_one_after_it_once_the_ledger_proves_the_payout()
 {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let (posted, payout) = payout(&money, &paid, PRICE).await;
    money.execute("DELETE FROM payout_obligation").await;

    let (status, recorded) = refund(&money, &paid, 1, 2_000, false).await;

    assert_eq!(posted, StatusCode::OK, "{payout}");
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["afterPayout"], true, "{recorded}");
    assert_eq!(receivable_of(&money, &paid.merchant).await, 2_000);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM payout_obligation \
                 WHERE debit_request_id = $1 AND provenance = 'VERIFIED_LEGACY'",
                &paid.debit
            )
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_of_a_payout_the_ledger_does_not_prove_is_not_recorded_and_the_payout_is_kept_apart()
 {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let (posted, payout) = payout(&money, &paid, PRICE).await;
    money
        .execute(
            "DELETE FROM payout_obligation; \
             UPDATE ledger_command SET fingerprint = repeat('0', 64) WHERE operation = 'PAYOUT'",
        )
        .await;

    let (status, answer) = refund(&money, &paid, 1, 2_000, true).await;

    assert_eq!(posted, StatusCode::OK, "{payout}");
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!(refunds_recorded(&money, &paid).await, 0);
    assert_eq!(money.balance_of(&paid.payer).await, 0);
    assert_eq!(lines_unproven(&money, &paid).await, 1);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM payout_obligation_unproven WHERE entry_key = 'payout:' || $1",
                &paid.payment_id
            )
            .await,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_the_ledger_could_not_place_is_no_longer_kept_apart_once_it_is_recorded() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let (posted, payout) = payout(&money, &paid, PRICE).await;
    money
        .execute("UPDATE payout_obligation SET debit_request_id = 'debit-of-nothing'")
        .await;
    let (unplaced, answer) = refund(&money, &paid, 1, 2_000, true).await;
    let kept_apart = lines_unproven(&money, &paid).await;
    sqlx::query("UPDATE payout_obligation SET debit_request_id = $1")
        .bind(&paid.debit)
        .execute(money.owner.pool())
        .await
        .unwrap();

    let (status, recorded) = refund(&money, &paid, 1, 2_000, true).await;

    assert_eq!(posted, StatusCode::OK, "{payout}");
    assert_eq!(unplaced, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!(kept_apart, 1);
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["afterPayout"], true, "{recorded}");
    assert_eq!(lines_unproven(&money, &paid).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_for_another_merchant_of_a_paid_out_payment_is_refused_for_good_and_marks_no_payout()
 {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let (posted, payout) = payout(&money, &paid, PRICE).await;
    let other = Paid {
        payment_id: paid.payment_id.clone(),
        debit: paid.debit.clone(),
        payer: paid.payer.clone(),
        merchant: new_member(),
    };

    let (status, answer) = refund(&money, &other, 1, 2_000, true).await;

    assert_eq!(posted, StatusCode::OK, "{payout}");
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(
        answer["error"], "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
        "{answer}"
    );
    assert_eq!(lines_unproven(&money, &paid).await, 0);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM payout_obligation_unproven WHERE entry_key = 'payout:' || $1",
                &paid.payment_id
            )
            .await,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_without_the_debit_of_its_payment_is_refused_and_writes_nothing() {
    let money = Money::start().await;
    let payment_id = new_member();
    let never_paid = Paid {
        debit: format!("payment-{payment_id}-decrease"),
        payment_id,
        payer: money.member_with_balance(0).await,
        merchant: new_member(),
    };

    let (status, refused) = refund(&money, &never_paid, 1, 2_000, false).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYMENT_DEBIT_NOT_IN_LEDGER", "{refused}");
    assert_eq!(refunds_recorded(&money, &never_paid).await, 0);
}

async fn written_for(money: &Money, paid: &Paid) -> i64 {
    money
        .count(
            "SELECT (SELECT count(*) FROM ledger_entry WHERE entry_key LIKE 'refund:' || $1 || ':%') \
                  + (SELECT count(*) FROM ledger_command WHERE business_id LIKE 'refund:' || $1 || ':%') \
                  + (SELECT count(*) FROM payment_refund WHERE payment_id = $1::bigint) \
                  + (SELECT count(*) FROM refund_line_unproven WHERE payment_id = $1::bigint)",
            &paid.payment_id,
        )
        .await
}

async fn decided_by_the_ledger_since(money: &Money) -> bool {
    sqlx::query_scalar("SELECT by_ledger_since IS NOT NULL FROM refund_line_authority")
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_route_of_the_side_a_caller_chose_is_gone_and_writes_nothing() {
    let money = Money::start().await;
    let (first, decided, later) = (paid(&money).await, paid(&money).await, paid(&money).await);
    let chosen_by_the_caller = |paid: &Paid, after_payout: bool| {
        json!({
            "paymentId": paid.payment_id,
            "refundId": "1",
            "debitRequestId": paid.debit,
            "payerId": paid.payer,
            "merchantId": paid.merchant,
            "amount": 2_000,
            "fee": 0,
            "afterPayout": after_payout,
        })
        .to_string()
    };

    let (before_a_decision, _) = money
        .post_json("/ledger/refunds", &chosen_by_the_caller(&first, true))
        .await;
    let written_before_a_decision = written_for(&money, &first).await;
    let turned_by_the_route_that_is_gone = decided_by_the_ledger_since(&money).await;
    let (status, recorded) = refund(&money, &decided, 1, 2_000, false).await;
    let (repeated, _) = money
        .post_json("/ledger/refunds", &chosen_by_the_caller(&decided, false))
        .await;
    let (after_a_decision, _) = money
        .post_json("/ledger/refunds", &chosen_by_the_caller(&later, false))
        .await;

    assert_eq!(before_a_decision, StatusCode::NOT_FOUND);
    assert_eq!(written_before_a_decision, 0);
    assert!(!turned_by_the_route_that_is_gone);
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(repeated, StatusCode::NOT_FOUND);
    assert_eq!(after_a_decision, StatusCode::NOT_FOUND);
    assert_eq!(written_for(&money, &first).await, 0);
    assert_eq!(written_for(&money, &later).await, 0);
    assert_eq!(money.balance_of(&first.payer).await, 0);
    assert_eq!(money.balance_of(&later.payer).await, 0);
    assert_eq!(money.balance_of(&decided.payer).await, 2_000);
    assert_eq!(refunds_recorded(&money, &decided).await, 1);
    assert_eq!(payables_of(&money, &first.merchant).await, PRICE);
    assert_eq!(payables_of(&money, &later.merchant).await, PRICE);
}

async fn kept_as_the_route_that_is_gone_recorded_it_after_the_payout(
    money: &Money,
    paid: &Paid,
    refund_id: i64,
    amount: i64,
) {
    let chosen = PaymentRefund {
        payment_id: paid.payment_id.clone(),
        refund_id: refund_id.to_string(),
        debit_request_id: paid.debit.clone(),
        payer_id: paid.payer.clone(),
        merchant_id: paid.merchant.clone(),
        amount,
        fee: 0,
        after_payout: true,
    };
    for statement in [
        "UPDATE ledger_line SET account_type = 'MERCHANT_RECEIVABLES' \
         WHERE entry_key = $1 AND account_type = 'MERCHANT_PAYABLES' AND $2 <> '' AND $3 <> ''",
        "UPDATE payment_refund SET after_payout = true, asked_after_payout = NULL \
         WHERE entry_key = $1 AND $2 <> '' AND $3 <> ''",
        "UPDATE ledger_command SET fingerprint = $2 \
         WHERE business_id = $1 AND operation = 'PAYMENT_REFUND' AND $3 <> ''",
        "UPDATE account_balance SET booked = (SELECT -sum(amount) FROM ledger_line \
                                              WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $3) \
         WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $3 AND $1 <> '' AND $2 <> ''",
    ] {
        let changed = sqlx::query(statement)
            .bind(chosen.key())
            .bind(Command::payment_refund(None, &chosen).fingerprint())
            .bind(&paid.merchant)
            .execute(money.owner.pool())
            .await
            .unwrap();
        assert!(changed.rows_affected() > 0, "{statement}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_kept_on_the_side_its_caller_chose_before_0_22_0_is_answered_as_it_was_recorded_and_gives_back_once()
 {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let (first, recorded) = refund(&money, &paid, 1, 2_000, true).await;
    kept_as_the_route_that_is_gone_recorded_it_after_the_payout(&money, &paid, 1, 2_000).await;

    let (again, repeated) = refund(&money, &paid, 1, 2_000, true).await;
    let (hinted_otherwise, same) = refund(&money, &paid, 1, 2_000, false).await;
    let (other, refused) = refund(&money, &paid, 1, 2_001, true).await;

    assert_eq!(first, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["afterPayout"], false, "{recorded}");
    assert_eq!(again, StatusCode::OK, "{repeated}");
    assert_eq!(repeated["afterPayout"], true, "{repeated}");
    assert_eq!(repeated["entryKey"], recorded["entryKey"], "{repeated}");
    assert_eq!(hinted_otherwise, StatusCode::OK, "{same}");
    assert_eq!(same, repeated);
    assert_eq!(other, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REFUND_RECORDED_OTHERWISE", "{refused}");
    assert_eq!(refunds_recorded(&money, &paid).await, 1);
    assert_eq!(money.balance_of(&paid.payer).await, 2_000);
    assert_eq!(receivable_of(&money, &paid.merchant).await, 2_000);
    assert_eq!(payables_of(&money, &paid.merchant).await, PRICE);
    assert_eq!(money.reconciliation().await["difference"], 0);
    assert_eq!(
        money.reconciliation().await["mismatchedAccountBalanceCount"],
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_refund_the_ledger_decides_is_noted_for_the_release_before() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let before = decided_by_the_ledger_since(&money).await;

    let (status, recorded) = refund(&money, &paid, 1, 2_000, false).await;

    assert!(!before);
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert!(decided_by_the_ledger_since(&money).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_the_ledger_could_not_place_is_no_longer_kept_apart_once_it_is_refused_for_good() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let (posted, payout) = payout(&money, &paid, PRICE).await;
    money
        .execute("UPDATE payout_obligation SET debit_request_id = 'debit-of-nothing'")
        .await;
    let (unplaced, answer) = refund(&money, &paid, 1, 2_000, true).await;
    let kept_apart = lines_unproven(&money, &paid).await;

    let (status, refused) = refund(&money, &paid, 1, PRICE + 1, true).await;

    assert_eq!(posted, StatusCode::OK, "{payout}");
    assert_eq!(unplaced, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!(kept_apart, 1);
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REFUND_OVER_THE_PAYMENT", "{refused}");
    assert_eq!(lines_unproven(&money, &paid).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_under_a_debit_the_ledger_does_not_name_for_the_payment_proves_no_payout_of_an_earlier_release()
 {
    let money = Money::start().await;
    let payment_id = new_member();
    let payer = money.member_with_balance(PRICE).await;
    let paid = Paid {
        debit: format!("order-{payment_id}"),
        payment_id,
        payer,
        merchant: new_member(),
    };
    money
        .pay(&paid.debit, &paid.payer, &paid.merchant, PRICE, "0")
        .await;
    let (posted, payout) = payout(&money, &paid, PRICE).await;
    money
        .execute(
            "DELETE FROM payout_obligation; DELETE FROM ledger_command WHERE operation = 'PAYOUT'",
        )
        .await;

    let (status, answer) = refund(&money, &paid, 1, 2_000, true).await;

    assert_eq!(posted, StatusCode::OK, "{payout}");
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!(lines_unproven(&money, &paid).await, 1);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM payout_obligation WHERE debit_request_id = $1",
                &paid.debit
            )
            .await,
        0
    );
    assert_eq!(money.balance_of(&paid.payer).await, 0);
}
