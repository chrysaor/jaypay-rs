mod support;

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, assert_refused, concurrently, new_member, new_request_id, payment_body};
use tokio::time::{Instant, sleep};

const CONCURRENT_REQUESTS: usize = 16;
const ACCOUNTS: [&str; 8] = [
    "/bank",
    "/wallets",
    "/merchantPayables",
    "/feeRevenue",
    "/walletBalances",
    "/difference",
    "/directTopUpClearing/balance",
    "/bankTransferClearing/balance",
];

type Changes = BTreeMap<&'static str, i64>;

fn changes(moved: &[(&'static str, i64)]) -> Changes {
    let mut changes: Changes = ACCOUNTS.iter().map(|account| (*account, 0)).collect();
    for (account, change) in moved {
        assert!(changes.contains_key(account), "{account}");
        changes.insert(account, *change);
    }
    changes
}

async fn change_since(money: &Money, before: &Value) -> Changes {
    let after = money.reconciliation().await;
    ACCOUNTS
        .iter()
        .map(|account| {
            let now = after.pointer(account).and_then(Value::as_i64);
            assert!(now.is_some(), "{account} {after}");
            (
                *account,
                now.unwrap() - before.pointer(account).unwrap().as_i64().unwrap(),
            )
        })
        .collect()
}

const REVISION_OF_THE_CONTROL_OF_A_NEW_DATABASE: i64 = 2;

fn fact(payment_id: &str, debit: &str, merchant: &str, owed: i64, recorded: &str) -> Value {
    json!({
        "paymentId": payment_id,
        "merchantId": merchant,
        "amount": owed,
        "recorded": recorded,
        "debitRequestId": debit,
        "entryKey": format!("payout:{payment_id}"),
        "currency": "KRW",
        "owed": owed,
        "offset": 0,
        "sent": owed,
        "controlRevision": REVISION_OF_THE_CONTROL_OF_A_NEW_DATABASE,
    })
}

async fn payout(
    money: &Money,
    payment_id: &str,
    debit: &str,
    merchant: &str,
    amount: i64,
) -> Value {
    let (status, body) = money
        .post_json(
            "/ledger/payouts",
            &payout_body(payment_id, debit, merchant, &amount.to_string()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn payout_body(payment_id: &str, debit: &str, merchant: &str, amount: &str) -> String {
    format!(
        r#"{{"paymentId":"{payment_id}","debitRequestId":"{debit}","merchantId":"{merchant}","amount":{amount}}}"#
    )
}

async fn confirm_payout(money: &Money, payment_id: &str) -> Value {
    let (status, body) = money
        .post_json(
            "/ledger/payouts/confirm",
            &json!({ "paymentId": payment_id }).to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn confirm_transfer(money: &Money, request_id: &str) -> Value {
    let (status, body) = money
        .post_json(
            "/ledger/transfers/confirm",
            &json!({ "requestId": request_id }).to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn transfer(money: &Money, request_id: &str, sender: &str, amount: i64) {
    let (status, body) = money
        .post_json(
            "/money/decrease",
            &format!(
                r#"{{"requestId":"{request_id}","targetMembershipId":"{sender}","amount":{amount},"bankTransfer":true}}"#
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["moneyChangingResultStatus"], 1, "{body}");
}

async fn refund(money: &Money, request_id: &str, refunded: &str) {
    let (status, body) = money.refund(request_id, refunded).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn payables_of(money: &Money, merchant: &str) -> i64 {
    money
        .count(
            "SELECT coalesce(-sum(amount), 0)::bigint FROM ledger_line WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
            merchant,
        )
        .await
}

async fn payables_lines_of(money: &Money, merchant: &str) -> i64 {
    money
        .count(
            "SELECT count(*) FROM ledger_line WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
            merchant,
        )
        .await
}

fn new_payment() -> String {
    new_member()
}

async fn member_with_balance(money: &Money, balance: i64) -> String {
    let member = new_member();
    money
        .applied("/money/increase", &new_request_id(), &member, balance)
        .await;
    member
}

#[tokio::test]
async fn a_direct_top_up_comes_out_of_the_direct_top_up_clearing_and_not_out_of_the_bank() {
    let money = Money::start().await;
    let before = money.reconciliation().await;

    money
        .applied("/money/increase", &new_request_id(), &new_member(), 10000)
        .await;

    let after = money.reconciliation().await;
    assert_eq!(
        change_since(&money, &before).await,
        changes(&[
            ("/wallets", 10000),
            ("/walletBalances", 10000),
            ("/directTopUpClearing/balance", 10000)
        ])
    );
    assert_eq!(
        after["directTopUpClearing"]["items"],
        before["directTopUpClearing"]["items"].as_i64().unwrap() + 1
    );
    assert!(after["directTopUpClearing"]["oldestItemAgeSeconds"].is_i64());
}

#[tokio::test]
async fn an_increase_named_as_the_credit_of_a_remittance_without_its_debit_is_a_direct_top_up() {
    let money = Money::start().await;
    let remittance = new_request_id();
    money
        .applied(
            "/money/decrease",
            &format!("remittance-{remittance}-decrease"),
            &member_with_balance(&money, 5000).await,
            1999,
        )
        .await;
    let before = money.reconciliation().await;

    money
        .applied(
            "/money/increase",
            &format!("remittance-{}-increase", new_request_id()),
            &new_member(),
            2000,
        )
        .await;
    money
        .applied(
            "/money/increase",
            &format!("remittance-{remittance}-increase"),
            &new_member(),
            2000,
        )
        .await;

    assert_eq!(
        change_since(&money, &before).await,
        changes(&[
            ("/wallets", 4000),
            ("/walletBalances", 4000),
            ("/directTopUpClearing/balance", 4000)
        ])
    );
}

#[tokio::test]
async fn a_payment_moves_money_from_the_wallet_to_the_payables_of_the_merchant_and_the_fee_revenue()
{
    let money = Money::start().await;
    let payer = member_with_balance(&money, 10000).await;
    let before = money.reconciliation().await;

    let paid = money
        .pay(&new_request_id(), &payer, &new_member(), 3000, "90")
        .await;

    assert_eq!(paid["moneyChangingResultStatus"], 1);
    assert_eq!(
        change_since(&money, &before).await,
        changes(&[
            ("/wallets", -3000),
            ("/merchantPayables", 2910),
            ("/feeRevenue", 90),
            ("/walletBalances", -3000)
        ])
    );
}

#[tokio::test]
async fn a_payment_writes_no_line_of_zero() {
    let money = Money::start().await;
    let payer = member_with_balance(&money, 10000).await;
    let without_fee = new_request_id();
    let all_fee = new_request_id();

    money
        .pay(&without_fee, &payer, &new_member(), 1000, "0")
        .await;
    money
        .pay(&all_fee, &payer, &new_member(), 1000, "1000")
        .await;

    let lines = |key: String| {
        let pool = money.database.pool().clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT account_type || ' ' || amount FROM ledger_line WHERE entry_key = $1 ORDER BY line_id",
            )
            .bind(key)
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(
        lines(without_fee).await,
        ["WALLET 1000", "MERCHANT_PAYABLES -1000"]
    );
    assert_eq!(lines(all_fee).await, ["WALLET 1000", "FEE_REVENUE -1000"]);
    assert_eq!(money.reconciliation().await["unbalancedEntries"], 0);
}

#[tokio::test]
async fn a_payout_the_bank_did_not_answer_waits_in_the_bank_transfer_clearing_and_leaves_the_bank_once_when_the_bank_confirms_it()
 {
    let money = Money::start().await;
    let merchant = new_member();
    let debit = new_request_id();
    money
        .pay(
            &debit,
            &member_with_balance(&money, 10000).await,
            &merchant,
            3000,
            "90",
        )
        .await;
    let payment_id = new_payment();
    let before = money.reconciliation().await;

    let recorded = payout(&money, &payment_id, &debit, &merchant, 2910).await;

    assert_eq!(
        payout(&money, &payment_id, &debit, &merchant, 2910).await,
        fact(&payment_id, &debit, &merchant, 2910, "BEFORE")
    );
    assert_eq!(recorded, fact(&payment_id, &debit, &merchant, 2910, "NOW"));
    assert_eq!(
        change_since(&money, &before).await,
        changes(&[
            ("/merchantPayables", -2910),
            ("/bankTransferClearing/balance", 2910)
        ])
    );
    assert_eq!(
        money.reconciliation().await["bankTransferClearing"]["items"],
        before["bankTransferClearing"]["items"].as_i64().unwrap() + 1
    );

    let confirmed = confirm_payout(&money, &payment_id).await;

    assert_eq!(confirm_payout(&money, &payment_id).await, confirmed);
    assert_eq!(confirmed, json!({ "paymentId": payment_id }));
    assert_eq!(
        change_since(&money, &before).await,
        changes(&[("/bank", -2910), ("/merchantPayables", -2910)])
    );
    assert_eq!(
        money.reconciliation().await["bankTransferClearing"]["items"],
        before["bankTransferClearing"]["items"]
    );
    assert_eq!(payables_of(&money, &merchant).await, 0);
}

#[tokio::test]
async fn the_oldest_item_of_a_clearing_account_is_reported_with_its_age() {
    let money = Money::start().await;
    let merchant = new_member();
    let debit = new_request_id();
    money
        .pay(
            &debit,
            &member_with_balance(&money, 10000).await,
            &merchant,
            3000,
            "90",
        )
        .await;
    let payment_id = new_payment();
    assert_eq!(
        money.reconciliation().await["bankTransferClearing"],
        json!({ "balance": 0, "items": 0, "oldestItemAgeSeconds": null })
    );
    payout(&money, &payment_id, &debit, &merchant, 2910).await;
    money
        .execute(&format!(
            "UPDATE ledger_entry SET recorded_at = now() - interval '3650 days' WHERE entry_key = 'payout:{payment_id}'"
        ))
        .await;

    assert!(
        money.reconciliation().await["bankTransferClearing"]["oldestItemAgeSeconds"]
            .as_i64()
            .unwrap()
            >= 3650 * 24 * 3600
    );
    confirm_payout(&money, &payment_id).await;
    assert_eq!(
        money.reconciliation().await["bankTransferClearing"]["oldestItemAgeSeconds"],
        Value::Null
    );
}

#[tokio::test]
async fn refuses_to_confirm_a_payout_that_was_not_recorded_and_changes_nothing() {
    let money = Money::start().await;
    let before = money.reconciliation().await;

    let (status, body) = money
        .post_json(
            "/ledger/payouts/confirm",
            &json!({ "paymentId": new_payment() }).to_string(),
        )
        .await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_refused(
        &body,
        "PAYOUT_NOT_RECORDED",
        "The payout of this paymentId was not recorded, so nothing was confirmed. Record it first.",
    );
    assert_eq!(change_since(&money, &before).await, changes(&[]));
}

#[tokio::test]
async fn a_transfer_to_a_bank_account_waits_in_the_bank_transfer_clearing_and_leaves_the_bank_once_when_the_bank_confirms_it()
 {
    let money = Money::start().await;
    let sender = member_with_balance(&money, 5000).await;
    let debit = format!("remittance-{}-decrease", new_request_id());
    let before = money.reconciliation().await;

    transfer(&money, &debit, &sender, 2000).await;

    assert_eq!(
        change_since(&money, &before).await,
        changes(&[
            ("/wallets", -2000),
            ("/walletBalances", -2000),
            ("/bankTransferClearing/balance", 2000)
        ])
    );
    assert_eq!(
        confirm_transfer(&money, &debit).await,
        json!({ "requestId": debit })
    );
    confirm_transfer(&money, &debit).await;
    assert_eq!(
        change_since(&money, &before).await,
        changes(&[
            ("/bank", -2000),
            ("/wallets", -2000),
            ("/walletBalances", -2000)
        ])
    );
}

#[tokio::test]
async fn a_transfer_the_bank_refused_leaves_the_bank_transfer_clearing_with_its_refund() {
    let money = Money::start().await;
    let sender = member_with_balance(&money, 5000).await;
    let debit = format!("remittance-{}-decrease", new_request_id());
    let before = money.reconciliation().await;

    transfer(&money, &debit, &sender, 2000).await;
    refund(&money, &new_request_id(), &debit).await;

    assert_eq!(change_since(&money, &before).await, changes(&[]));
}

#[tokio::test]
async fn confirming_a_decrease_that_is_no_transfer_to_a_bank_account_moves_nothing() {
    let money = Money::start().await;
    let debit = new_request_id();
    money
        .applied(
            "/money/decrease",
            &debit,
            &member_with_balance(&money, 5000).await,
            2000,
        )
        .await;
    let before = money.reconciliation().await;

    confirm_transfer(&money, &debit).await;
    confirm_transfer(&money, &new_request_id()).await;

    assert_eq!(change_since(&money, &before).await, changes(&[]));
}

#[tokio::test]
async fn refuses_a_confirmation_without_a_usable_id() {
    let money = Money::start().await;

    for (path, body, error) in [
        (
            "/ledger/transfers/confirm",
            r#"{"requestId":"has spaces"}"#,
            "INVALID_REQUEST_ID",
        ),
        ("/ledger/transfers/confirm", r#"{}"#, "INVALID_REQUEST_ID"),
        (
            "/ledger/payouts/confirm",
            r#"{"paymentId":"p-1"}"#,
            "INVALID_PAYMENT_ID",
        ),
        ("/ledger/payouts/confirm", r#"{}"#, "INVALID_PAYMENT_ID"),
        (
            "/ledger/payouts/confirm",
            r#"{"paymentId":"1234567890123456789"}"#,
            "INVALID_PAYMENT_ID",
        ),
    ] {
        let (status, refused) = money.post_json(path, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {body}");
        assert_eq!(refused["error"], error, "{path} {body}");
    }
    let (status, refused) = money
        .post_json("/ledger/payouts/confirm", r#"{"paymentId":"x"}"#)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_refused(
        &refused,
        "INVALID_PAYMENT_ID",
        "Send the paymentId as a payment number.",
    );
}

async fn paid(money: &Money, merchant: &str, price: i64, fee: &str) -> String {
    let debit = new_request_id();
    money
        .pay(
            &debit,
            &member_with_balance(money, price).await,
            merchant,
            price,
            fee,
        )
        .await;
    debit
}

#[tokio::test]
async fn refuses_a_payout_whose_payment_has_no_debit_in_the_ledger_and_writes_nothing() {
    let money = Money::start().await;
    let merchant = new_member();
    let payment_id = new_payment();
    let plain_debit = new_request_id();
    money
        .applied(
            "/money/decrease",
            &plain_debit,
            &member_with_balance(&money, 5000).await,
            3000,
        )
        .await;
    let before = money.reconciliation().await;

    for debit in [format!("payment-{payment_id}-decrease"), plain_debit] {
        let (status, refused) = money
            .post_json(
                "/ledger/payouts",
                &payout_body(&payment_id, &debit, &merchant, "2910"),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{debit}");
        assert_refused(
            &refused,
            "PAYMENT_DEBIT_NOT_IN_LEDGER",
            "The ledger holds no debit of a payment under this debitRequestId, so the payout was not recorded.",
        );
    }

    assert_eq!(change_since(&money, &before).await, changes(&[]));
    assert_eq!(payables_lines_of(&money, &merchant).await, 0);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key LIKE '%' || $1",
                &payment_id
            )
            .await,
        0
    );
}

#[tokio::test]
async fn refuses_a_payout_that_does_not_match_the_debit_of_its_payment_and_names_what_differs() {
    let money = Money::start().await;
    let merchant = new_member();
    let debit = paid(&money, &merchant, 3000, "90").await;
    let before = money.reconciliation().await;

    for (merchant, amount, fee, error, message) in [
        (
            new_member(),
            "2910",
            "",
            "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
            "The debit under this debitRequestId paid another merchant, so the payout was not recorded.",
        ),
        (
            merchant.clone(),
            "2911",
            "",
            "PAYMENT_DEBIT_OF_ANOTHER_AMOUNT",
            "The debit under this debitRequestId owes the merchant another amount, so the payout was not recorded.",
        ),
        (
            merchant.clone(),
            "2910",
            r#","fee":91"#,
            "PAYMENT_DEBIT_OF_ANOTHER_FEE",
            "The debit under this debitRequestId took another fee, so the payout was not recorded.",
        ),
    ] {
        let (status, refused) = money
            .post_json(
                "/ledger/payouts",
                &format!(
                    r#"{{"paymentId":"{}","debitRequestId":"{debit}","merchantId":"{merchant}","amount":{amount}{fee}}}"#,
                    new_payment()
                ),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{error}");
        assert_refused(&refused, error, message);
    }

    assert_eq!(change_since(&money, &before).await, changes(&[]));
}

#[tokio::test]
async fn a_payout_that_names_the_fee_of_its_debit_is_recorded() {
    let money = Money::start().await;
    let merchant = new_member();
    let debit = paid(&money, &merchant, 3000, "90").await;
    let all_fee = paid(&money, &merchant, 1000, "1000").await;
    let payment_id = new_payment();

    let (status, recorded) = money
        .post_json(
            "/ledger/payouts",
            &format!(
                r#"{{"paymentId":"{payment_id}","debitRequestId":"{debit}","merchantId":"{merchant}","amount":2910,"fee":90}}"#
            ),
        )
        .await;
    let (_, nothing_owed) = money
        .post_json(
            "/ledger/payouts",
            &format!(
                r#"{{"paymentId":"{}","debitRequestId":"{all_fee}","merchantId":"{merchant}","amount":1,"fee":1000}}"#,
                new_payment()
            ),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded, fact(&payment_id, &debit, &merchant, 2910, "NOW"));
    assert_eq!(nothing_owed["error"], "PAYMENT_DEBIT_OF_ANOTHER_AMOUNT");
    assert_eq!(payables_of(&money, &merchant).await, 0);
}

#[tokio::test]
async fn a_payout_recorded_with_an_opening_entry_before_this_release_is_answered_again_and_nothing_is_written()
 {
    let money = Money::start().await;
    let merchant = new_member();
    let payment_id = new_payment();
    let debit = format!("payment-{payment_id}-decrease");
    money
        .execute(&format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('opening:payment:{payment_id}', now()), ('payout:{payment_id}', now()); \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES \
             ('opening:payment:{payment_id}', 'BANK', '', 2910), ('opening:payment:{payment_id}', 'MERCHANT_PAYABLES', '{merchant}', -2910), \
             ('payout:{payment_id}', 'MERCHANT_PAYABLES', '{merchant}', 2910), ('payout:{payment_id}', 'BANK_TRANSFER_CLEARING', 'payout:{payment_id}', -2910)"
        ))
        .await;
    let before = money.reconciliation().await;

    let recorded = payout(&money, &payment_id, &debit, &merchant, 2910).await;
    confirm_payout(&money, &payment_id).await;

    let mut without_a_proved_debit = fact(&payment_id, &debit, &merchant, 2910, "BEFORE");
    without_a_proved_debit["debitRequestId"] = Value::Null;
    without_a_proved_debit["controlRevision"] = Value::Null;
    assert_eq!(recorded, without_a_proved_debit);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM payout_obligation WHERE payment_id::text = $1",
                &payment_id
            )
            .await,
        0
    );
    assert_eq!(
        change_since(&money, &before).await,
        changes(&[("/bank", -2910), ("/bankTransferClearing/balance", -2910)])
    );
    assert_eq!(payables_of(&money, &merchant).await, 0);
    assert_eq!(payables_lines_of(&money, &merchant).await, 2);
}

#[tokio::test]
async fn refuses_a_payout_that_reuses_a_payment_for_another_merchant_or_amount() {
    let money = Money::start().await;
    let merchant = new_member();
    let payment_id = new_payment();
    let debit = paid(&money, &merchant, 3000, "90").await;
    payout(&money, &payment_id, &debit, &merchant, 2910).await;
    let before = money.reconciliation().await;

    for body in [
        payout_body(&payment_id, &debit, &merchant, "2911"),
        payout_body(&payment_id, &debit, &new_member(), "2910"),
    ] {
        let (status, refused) = money.post_json("/ledger/payouts", &body).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_refused(
            &refused,
            "PAYOUT_RECORDED_OTHERWISE",
            "The payout of this paymentId was already recorded for another merchant or amount.",
        );
    }

    assert_eq!(change_since(&money, &before).await, changes(&[]));
}

#[tokio::test]
async fn refuses_a_payout_without_a_payment_its_debit_a_merchant_and_an_amount() {
    let money = Money::start().await;

    for (fields, error) in [
        (
            r#""paymentId":"x1","debitRequestId":"d-1","merchantId":"5","amount":10"#,
            "INVALID_PAYMENT_ID",
        ),
        (
            r#""paymentId":"1","merchantId":"5","amount":10"#,
            "INVALID_REQUEST_ID",
        ),
        (
            r#""paymentId":"1","debitRequestId":"d:1","merchantId":"5","amount":10"#,
            "INVALID_REQUEST_ID",
        ),
        (
            r#""paymentId":"1","debitRequestId":"d-1","merchantId":"m","amount":10"#,
            "INVALID_MEMBERSHIP_ID",
        ),
        (
            r#""paymentId":"1","debitRequestId":"d-1","merchantId":"5","amount":0"#,
            "INVALID_AMOUNT",
        ),
        (
            r#""paymentId":"1","debitRequestId":"d-1","merchantId":"5","amount":10,"fee":-1"#,
            "INVALID_FEE",
        ),
        (
            r#""paymentId":"1","debitRequestId":"d-1","merchantId":"5","amount":10,"fee":1.5"#,
            "INVALID_FEE",
        ),
    ] {
        let (status, refused) = money
            .post_json("/ledger/payouts", &format!("{{{fields}}}"))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{fields}");
        assert_eq!(refused["error"], error, "{fields}");
    }
    assert_eq!(money.reconciliation().await["bank"], 0);
}

#[tokio::test]
async fn refuses_a_payment_whose_fee_is_not_a_whole_number_up_to_the_price_and_changes_nothing() {
    let money = Money::start().await;
    let payer = member_with_balance(&money, 5000).await;
    let before = money.reconciliation().await;

    for fee in ["-1", "3001", "1.5", "\"ten\"", "null"] {
        let (status, refused) = money
            .post_json(
                "/money/decrease",
                &payment_body(&new_request_id(), &payer, &new_member(), 3000, fee),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{fee}");
        assert!(
            refused["error"] == "INVALID_FEE" || refused["error"] == "INVALID_REQUEST",
            "{fee} {refused}"
        );
    }
    let (_, refused) = money
        .post_json(
            "/money/decrease",
            &payment_body(&new_request_id(), &payer, &new_member(), 3000, "-1"),
        )
        .await;
    assert_refused(
        &refused,
        "INVALID_FEE",
        "Send a fee that is a whole number from 0 to the amount.",
    );
    let (_, refused) = money
        .post_json(
            "/money/decrease",
            &format!(
                r#"{{"requestId":"{}","targetMembershipId":"{payer}","amount":3000,"merchantId":"m","fee":1}}"#,
                new_request_id()
            ),
        )
        .await;
    assert_refused(
        &refused,
        "INVALID_MEMBERSHIP_ID",
        "Send the merchantId as a member number.",
    );

    assert_eq!(change_since(&money, &before).await, changes(&[]));
}

#[tokio::test]
async fn the_debit_of_a_remittance_sends_the_money_out_of_the_bank_and_its_credit_brings_it_back() {
    let money = Money::start().await;
    let sender = member_with_balance(&money, 5000).await;
    let remittance = new_request_id();
    let before = money.reconciliation().await;

    money
        .applied(
            "/money/decrease",
            &format!("remittance-{remittance}-decrease"),
            &sender,
            2000,
        )
        .await;
    money
        .applied(
            "/money/increase",
            &format!("remittance-{remittance}-increase"),
            &new_member(),
            2000,
        )
        .await;

    assert_eq!(change_since(&money, &before).await, changes(&[]));
}

#[tokio::test]
async fn a_refund_takes_back_exactly_what_its_decrease_recorded() {
    let money = Money::start().await;
    let payer = member_with_balance(&money, 5000).await;
    let decrease = new_request_id();
    money
        .pay(&decrease, &payer, &new_member(), 3000, "90")
        .await;
    let before = money.reconciliation().await;

    refund(&money, &new_request_id(), &decrease).await;

    assert_eq!(
        change_since(&money, &before).await,
        changes(&[
            ("/wallets", 3000),
            ("/merchantPayables", -2910),
            ("/feeRevenue", -90),
            ("/walletBalances", 3000)
        ])
    );
}

#[tokio::test]
async fn a_refund_of_a_decrease_the_ledger_does_not_hold_brings_the_money_from_the_bank() {
    let money = Money::start().await;
    let member = member_with_balance(&money, 5000).await;
    let decrease = new_request_id();
    money
        .applied("/money/decrease", &decrease, &member, 2000)
        .await;
    money
        .execute(&format!(
            "DELETE FROM ledger_line WHERE entry_key = '{decrease}'; DELETE FROM ledger_fact WHERE entry_key = '{decrease}'; DELETE FROM ledger_entry WHERE entry_key = '{decrease}'"
        ))
        .await;
    let before = money.reconciliation().await;

    refund(&money, &new_request_id(), &decrease).await;

    assert_eq!(
        change_since(&money, &before).await,
        changes(&[
            ("/bank", 2000),
            ("/wallets", 2000),
            ("/walletBalances", 2000)
        ])
    );
}

#[tokio::test]
async fn a_refused_change_records_nothing() {
    let money = Money::start().await;
    let payer = member_with_balance(&money, 1000).await;
    let before = money.reconciliation().await;

    let refused = money
        .pay(&new_request_id(), &payer, &new_member(), 3000, "90")
        .await;

    assert_eq!(refused["moneyChangingResultStatus"], 2);
    assert_eq!(change_since(&money, &before).await, changes(&[]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_copies_of_one_payment_record_it_once() {
    let money = Arc::new(Money::start().await);
    let payer = Arc::new(member_with_balance(&money, 10000).await);
    let merchant = Arc::new(new_member());
    let request_id = Arc::new(new_request_id());
    let before = money.reconciliation().await;

    concurrently(CONCURRENT_REQUESTS, || {
        let (money, payer, merchant, request_id) = (
            money.clone(),
            payer.clone(),
            merchant.clone(),
            request_id.clone(),
        );
        async move { money.pay(&request_id, &payer, &merchant, 3000, "90").await }
    })
    .await;

    assert_eq!(
        change_since(&money, &before).await,
        changes(&[
            ("/wallets", -3000),
            ("/merchantPayables", 2910),
            ("/feeRevenue", 90),
            ("/walletBalances", -3000)
        ])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_copies_of_one_payout_record_it_once() {
    let money = Arc::new(Money::start().await);
    let merchant = Arc::new(new_member());
    let debit = Arc::new(new_request_id());
    money
        .pay(
            &debit,
            &member_with_balance(&money, 10000).await,
            &merchant,
            3000,
            "90",
        )
        .await;
    let payment_id = Arc::new(new_payment());
    let before = money.reconciliation().await;

    concurrently(CONCURRENT_REQUESTS, || {
        let (money, payment_id, debit, merchant) = (
            money.clone(),
            payment_id.clone(),
            debit.clone(),
            merchant.clone(),
        );
        async move { payout(&money, &payment_id, &debit, &merchant, 2910).await }
    })
    .await;
    concurrently(CONCURRENT_REQUESTS, || {
        let (money, payment_id) = (money.clone(), payment_id.clone());
        async move { confirm_payout(&money, &payment_id).await }
    })
    .await;

    assert_eq!(
        change_since(&money, &before).await,
        changes(&[("/bank", -2910), ("/merchantPayables", -2910)])
    );
    assert_eq!(payables_of(&money, &merchant).await, 0);
}

#[tokio::test]
async fn a_wallet_changed_past_the_ledger_shows_as_a_difference_and_a_mismatched_wallet() {
    let money = Money::start().await;
    let member = member_with_balance(&money, 4000).await;
    let before = money.reconciliation().await;

    money
        .execute(&format!(
            "UPDATE wallet SET balance = balance + 500 WHERE membership_id = {member}"
        ))
        .await;

    let after = money.reconciliation().await;
    assert_eq!(
        change_since(&money, &before).await,
        changes(&[("/walletBalances", 500), ("/difference", -500)])
    );
    assert_eq!(
        after["mismatchedWalletCount"],
        before["mismatchedWalletCount"].as_i64().unwrap() + 1
    );
    assert_eq!(
        after["mismatchedWallets"],
        json!([{ "membershipId": member, "currency": "KRW", "walletBalance": 4500, "ledgerBalance": 4000 }])
    );

    money
        .execute(&format!(
            "UPDATE wallet SET balance = balance - 500 WHERE membership_id = {member}"
        ))
        .await;
    assert_eq!(money.reconciliation().await["mismatchedWallets"], json!([]));
}

#[tokio::test]
async fn lists_the_first_fifty_mismatched_wallets_by_member_and_counts_them_all() {
    let money = Money::start().await;
    money
        .execute(
            "INSERT INTO wallet (membership_id, balance, aggregate_identifier) SELECT n, n, '' FROM generate_series(1, 60) n",
        )
        .await;

    let reconciliation = money.reconciliation().await;

    assert_eq!(reconciliation["mismatchedWalletCount"], 60);
    let shown = reconciliation["mismatchedWallets"].as_array().unwrap();
    assert_eq!(shown.len(), 50);
    assert_eq!(
        shown[0],
        json!({ "membershipId": "1", "currency": "KRW", "walletBalance": 1, "ledgerBalance": 0 })
    );
    assert_eq!(shown[1]["membershipId"], "10");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_top_up_that_commits_while_the_reconciliation_is_read_shows_no_difference() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = format!("recharge-{}", new_request_id());
    money
        .execute(&format!(
            "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
             VALUES ('{request_id}', {member}, 'INCREASE', 10000, 'PENDING', now())"
        ))
        .await;
    let before = money.reconciliation().await;

    let outside_the_service = money.postgres.database().await;
    let mut top_up = outside_the_service.pool().begin().await.unwrap();
    sqlx::query("LOCK TABLE wallet IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *top_up)
        .await
        .unwrap();
    let waiting = |readers: i64| {
        let pool = outside_the_service.pool().clone();
        async move {
            let patience = Instant::now() + Duration::from_secs(30);
            while sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM pg_locks WHERE relation = 'wallet'::regclass AND NOT granted",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
                < readers
            {
                assert!(
                    Instant::now() < patience,
                    "{readers} reads of the wallets wait for the lock"
                );
                sleep(Duration::from_millis(10)).await;
            }
        }
    };
    waiting(1).await;
    let reading = tokio::spawn(reqwest::get(format!(
        "{}/ledger/reconciliation",
        money.service
    )));
    waiting(2).await;
    let credited = money_service::application::carry_top_up(
        &mut *top_up,
        &money_service::application::TopUpCommand::new(
            money_service::application::TopUpStep::Credit,
            &request_id,
            &member,
            10000,
        ),
    )
    .await
    .unwrap();
    assert!(matches!(
        credited,
        money_service::application::TopUpAnswer::Now(_)
    ));
    top_up.commit().await.unwrap();
    let during: Value = reading.await.unwrap().unwrap().json().await.unwrap();

    assert_eq!(during["difference"], before["difference"]);
    assert_eq!(
        during["mismatchedWalletCount"],
        before["mismatchedWalletCount"]
    );
    assert_eq!(during["walletBalances"], before["walletBalances"]);
    assert_eq!(
        change_since(&money, &before).await,
        changes(&[
            ("/bank", 10000),
            ("/wallets", 10000),
            ("/walletBalances", 10000)
        ])
    );
}

#[tokio::test]
async fn every_entry_is_balanced() {
    let money = Money::start().await;
    let payer = member_with_balance(&money, 5000).await;
    let decrease = new_request_id();
    money
        .pay(&decrease, &payer, &new_member(), 3000, "90")
        .await;
    refund(&money, &new_request_id(), &decrease).await;

    let reconciliation = money.reconciliation().await;

    assert_eq!(reconciliation["unbalancedEntries"], 0);
    let unbalanced: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT entry_key FROM ledger_line GROUP BY entry_key HAVING sum(amount) <> 0 OR count(*) < 2) unbalanced",
    )
    .fetch_one(money.database.pool())
    .await
    .unwrap();
    assert_eq!(unbalanced, 0);
}

#[tokio::test]
async fn an_entry_whose_lines_do_not_add_up_is_counted() {
    let money = Money::start().await;
    money
        .execute(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('broken', now()); \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ('broken', 'BANK', '', 5)",
        )
        .await;

    assert_eq!(money.reconciliation().await["unbalancedEntries"], 1);
}

#[tokio::test]
async fn the_reconciliation_answers_its_fields_in_one_order() {
    let money = Money::start().await;
    let response = money
        .client()
        .get(format!("{}/ledger/reconciliation", money.service))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    let (figures, run) = response.split_once(r#","runId":"#).unwrap();
    let (run_id, read) = run.split_once(',').unwrap();

    assert_eq!(
        figures,
        r#"{"bank":0,"wallets":0,"merchantPayables":0,"feeRevenue":0,"directTopUpClearing":{"balance":0,"items":0,"oldestItemAgeSeconds":null},"bankTransferClearing":{"balance":0,"items":0,"oldestItemAgeSeconds":null},"walletBalances":0,"difference":0,"unbalancedEntries":0,"mismatchedWalletCount":0,"mismatchedWallets":[],"rechargeSuspense":{"balance":0,"items":0,"oldestItemAgeSeconds":null},"merchantReceivables":0,"merchantWriteOffExpense":0,"paidAheadOfBank":0,"adjustments":0,"bankClaims":0,"bankClaimsDifference":0,"mismatchedAccountBalanceCount":0,"mismatchedAccountBalances":[],"mismatchedReservedCount":0,"mismatchedReserved":[]"#
    );
    assert!(run_id.parse::<i64>().unwrap() > 0, "{response}");
    assert!(
        read.starts_with(r#""result":"NOT_APPLICABLE","readAt":""#)
            && read.ends_with(
                r#"Z","findings":[],"contract":2,"freshness":"SHARED","scope":"CLEAN","merchantOverflow":false,"merchantDifferenceCount":0,"merchantsDiffering":[],"merchantDifferences":[]}"#
            ),
        "{response}"
    );
}
