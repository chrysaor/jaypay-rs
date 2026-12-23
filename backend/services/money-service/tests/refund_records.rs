mod support;

use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use money_service::adapter::{
    payment_records::COMMANDS_OF,
    refund_records::{RECORDS_OF, TOTALS_OF},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;
use support::{Money, new_member, new_request_id};

const CALLER: &str = "payment-service";
const RECORDS: &str = "/ledger/refund-records";
const DECIDED_BY_THE_LEDGER: &str = "/ledger/refund-decisions";
const DECIDED_BY_THE_CALLER: &str = "/ledger/refunds";
const PRICE: i64 = 10_000;
const FEE: i64 = 300;

async fn sent(money: &Money, caller: &str, path: &str, body: &Value) -> (StatusCode, Value) {
    money
        .send(
            money
                .client()
                .post(format!("{}{path}", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-service", caller)
                .body(body.to_string()),
        )
        .await
}

async fn done(money: &Money, path: &str, body: &Value) -> Value {
    let (status, answer) = sent(money, CALLER, path, body).await;
    assert_eq!(status, StatusCode::OK, "{path} {answer}");
    answer
}

struct Paid {
    payment_id: String,
    debit: String,
    payer: String,
    merchant: String,
}

async fn paid(money: &Money, payment_id: i64) -> Paid {
    let paid = Paid {
        payment_id: payment_id.to_string(),
        debit: format!("payment-{payment_id}-decrease"),
        payer: money.member_with_balance(PRICE).await,
        merchant: new_member(),
    };
    money
        .pay(
            &paid.debit,
            &paid.payer,
            &paid.merchant,
            PRICE,
            &FEE.to_string(),
        )
        .await;
    paid
}

impl Paid {
    fn asks(&self, refund_id: i64, amount: i64, fee: i64, after_payout: bool) -> Value {
        json!({
            "paymentId": self.payment_id,
            "refundId": refund_id.to_string(),
            "debitRequestId": self.debit,
            "payerId": self.payer,
            "merchantId": self.merchant,
            "amount": amount,
            "fee": fee,
            "afterPayout": after_payout,
        })
    }

    fn key(&self, refund_id: i64) -> String {
        format!("refund:{}:{refund_id}", self.payment_id)
    }

    fn told(&self, refund_id: i64, amount: i64, fee: i64, after: bool, asked: Value) -> Value {
        json!({
            "paymentId": self.payment_id,
            "refundId": refund_id.to_string(),
            "entryKey": self.key(refund_id),
            "records": "REFUNDED",
            "debitRequestId": self.debit,
            "payerId": self.payer,
            "merchantId": self.merchant,
            "amount": amount,
            "fee": fee,
            "currency": "KRW",
            "afterPayout": after,
            "askedAfterPayout": asked,
            "evidence": null,
        })
    }

    async fn paid_out(&self, money: &Money, amount: i64, fee: i64) {
        let payout = json!({
            "paymentId": self.payment_id,
            "debitRequestId": self.debit,
            "merchantId": self.merchant,
            "amount": amount,
            "fee": fee,
        });
        done(money, "/ledger/payouts", &payout).await;
    }
}

fn nothing(payment_id: i64, refund_id: i64) -> Value {
    json!({
        "paymentId": payment_id.to_string(),
        "refundId": refund_id.to_string(),
        "entryKey": format!("refund:{payment_id}:{refund_id}"),
        "records": "NOTHING",
        "debitRequestId": null,
        "payerId": null,
        "merchantId": null,
        "amount": null,
        "fee": null,
        "currency": null,
        "afterPayout": null,
        "askedAfterPayout": null,
        "evidence": null,
    })
}

fn total(payment_id: i64, count: i64, amount: i64, fee: i64, reversed_whole: bool) -> Value {
    json!({
        "paymentId": payment_id.to_string(),
        "debitRequestId": format!("payment-{payment_id}-decrease"),
        "refundCount": count,
        "amount": amount,
        "fee": fee,
        "reversedWhole": reversed_whole,
    })
}

fn asked(refunds: &[(i64, i64)]) -> Value {
    let refunds: Vec<Value> = refunds
        .iter()
        .map(|(payment, refund)| {
            json!({"paymentId": payment.to_string(), "refundId": refund.to_string()})
        })
        .collect();
    json!({ "refunds": refunds })
}

async fn read(money: &Money, refunds: &[(i64, i64)]) -> Value {
    let answer = done(money, RECORDS, &asked(refunds)).await;
    assert!(answer["readAt"].is_string() && answer["watermark"].is_string());
    answer
}

async fn record(money: &Money, payment_id: i64, refund_id: i64) -> Value {
    let answer = read(money, &[(payment_id, refund_id)]).await;
    let refunds = answer["refunds"].as_array().unwrap();
    assert_eq!(refunds.len(), 1, "{answer}");
    refunds[0].clone()
}

async fn reason(money: &Money, payment_id: i64, refund_id: i64) -> String {
    let told = record(money, payment_id, refund_id).await;
    assert_eq!(told["records"], "DISAGREES", "{told}");
    for field in [
        "debitRequestId",
        "payerId",
        "merchantId",
        "amount",
        "fee",
        "currency",
        "afterPayout",
        "askedAfterPayout",
    ] {
        assert_eq!(told.get(field), Some(&Value::Null), "{field} of {told}");
    }
    told["evidence"]["reason"].as_str().unwrap().to_owned()
}

async fn owner_runs(money: &Money, sql: &'static str, bound: &str) {
    let changed = sqlx::query(sql)
        .bind(bound)
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert!(changed.rows_affected() > 0, "{sql}");
}

#[tokio::test]
async fn refunds_before_and_after_the_payout_are_told_with_every_split_of_the_fee() {
    let money = Money::start().await;
    let (before, after) = (paid(&money, 1).await, paid(&money, 2).await);
    after.paid_out(&money, PRICE - FEE, FEE).await;
    let splits = [(1, 4000, 120), (2, 1000, 0), (3, 180, 180), (4, 4820, 0)];
    for (refund, amount, fee) in splits {
        for paid in [&before, &after] {
            for _ in 0..2 {
                let body = paid.asks(refund, amount, fee, false);
                done(&money, DECIDED_BY_THE_LEDGER, &body).await;
            }
        }
    }

    let answer = read(
        &money,
        &[
            (2, 4),
            (1, 3),
            (2, 1),
            (1, 1),
            (1, 2),
            (2, 3),
            (2, 2),
            (1, 4),
        ],
    )
    .await;

    let expected: Vec<Value> = [(&before, false), (&after, true)]
        .iter()
        .flat_map(|(paid, side)| {
            splits.map(|(refund, amount, fee)| paid.told(refund, amount, fee, *side, json!(false)))
        })
        .collect();
    assert_eq!(answer["refunds"], json!(expected));
    assert_eq!(
        answer["payments"],
        json!([
            total(1, 4, PRICE, FEE, false),
            total(2, 4, PRICE, FEE, false)
        ])
    );
}

#[tokio::test]
async fn a_refund_whose_caller_chose_the_side_as_before_0_22_0_is_told_the_same_way() {
    let money = Money::start().await;
    let (before, after) = (paid(&money, 1).await, paid(&money, 2).await);
    after.paid_out(&money, PRICE - FEE, FEE).await;
    for (refund, amount, fee) in [(1, 4000, 120), (2, 1000, 0), (3, 180, 180)] {
        for (paid, side) in [(&before, false), (&after, true)] {
            let (status, answer) = money
                .post_json(
                    DECIDED_BY_THE_CALLER,
                    &paid.asks(refund, amount, fee, side).to_string(),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{answer}");
        }
    }

    for (refund, amount, fee) in [(1, 4000, 120), (2, 1000, 0), (3, 180, 180)] {
        for (payment, paid, side) in [(1, &before, false), (2, &after, true)] {
            assert_eq!(
                record(&money, payment, refund).await,
                paid.told(refund, amount, fee, side, Value::Null)
            );
        }
    }
}

#[tokio::test]
async fn a_refund_never_asked_or_refused_is_told_as_nothing_beside_one_that_was_made() {
    let money = Money::start().await;
    let first = paid(&money, 1).await;
    paid(&money, 11).await;
    done(
        &money,
        DECIDED_BY_THE_LEDGER,
        &first.asks(1, 9000, 270, false),
    )
    .await;
    let refusals = [
        first.asks(2, 1001, 0, false),
        first.asks(3, 1000, 31, false),
        json!({"payerId": new_member()}),
        json!({"merchantId": new_member()}),
    ];
    for (refund, changed) in (2..).zip(refusals) {
        let mut body = first.asks(refund, 500, 15, false);
        for (field, value) in changed.as_object().unwrap() {
            body[field] = value.clone();
        }
        let (status, refused) = sent(&money, CALLER, DECIDED_BY_THE_LEDGER, &body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    }
    money.members.invalid(&first.payer);
    let (status, refused) = sent(
        &money,
        CALLER,
        DECIDED_BY_THE_LEDGER,
        &first.asks(6, 500, 15, false),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "NO_WALLET_TO_RECEIVE");

    let answer = read(
        &money,
        &[
            (11, 1),
            (1, 6),
            (1, 5),
            (1, 4),
            (1, 3),
            (1, 2),
            (1, 1),
            (9, 1),
        ],
    )
    .await;

    assert_eq!(
        answer["refunds"],
        json!([
            first.told(1, 9000, 270, false, json!(false)),
            nothing(1, 2),
            nothing(1, 3),
            nothing(1, 4),
            nothing(1, 5),
            nothing(1, 6),
            nothing(9, 1),
            nothing(11, 1),
        ])
    );
    assert_eq!(
        answer["payments"],
        json!([
            total(1, 1, 9000, 270, false),
            total(9, 0, 0, 0, false),
            total(11, 0, 0, 0, false),
        ])
    );
}

#[tokio::test]
async fn a_debit_given_back_whole_is_told_apart_from_its_refunds() {
    let money = Money::start().await;
    let paid = paid(&money, 1).await;
    let (status, reversed) = money.refund(&new_request_id(), &paid.debit).await;
    assert_eq!(status, StatusCode::OK, "{reversed}");

    let answer = read(&money, &[(1, 1)]).await;

    assert_eq!(answer["refunds"], json!([nothing(1, 1)]));
    assert_eq!(answer["payments"], json!([total(1, 0, 0, 0, true)]));
}

#[tokio::test]
async fn the_total_of_a_payment_counts_the_refunds_that_were_not_asked_for_and_never_overflows() {
    let money = Money::start().await;
    let (first, second) = (paid(&money, 1).await, paid(&money, 2).await);
    for refund in 1..=3 {
        for paid in [&first, &second] {
            done(
                &money,
                DECIDED_BY_THE_LEDGER,
                &paid.asks(refund, 1000, 30, false),
            )
            .await;
        }
    }

    let answer = read(&money, &[(1, 2)]).await;
    assert_eq!(answer["payments"], json!([total(1, 3, 3000, 90, false)]));

    owner_runs(
        &money,
        "UPDATE payment_refund SET amount = 9223372036854775807 WHERE debit_request_id = $1",
        &first.debit,
    )
    .await;
    let answer = read(&money, &[(1, 2), (2, 2)]).await;
    assert_eq!(answer["refunds"][0]["records"], "DISAGREES");
    assert_eq!(answer["refunds"][1]["records"], "REFUNDED");
    assert_eq!(
        answer["payments"],
        json!([
            total(1, 3, i64::MAX, 90, false),
            total(2, 3, 3000, 90, false)
        ])
    );
}

#[tokio::test]
async fn a_refund_whose_records_do_not_tell_one_refund_disagrees_and_says_why() {
    let money = Money::start().await;
    let paid = paid(&money, 1).await;
    for refund in [1, 2] {
        done(
            &money,
            DECIDED_BY_THE_LEDGER,
            &paid.asks(refund, 4000, 120, false),
        )
        .await;
    }
    let agreed = |refund| paid.told(refund, 4000, 120, false, json!(false));
    for (breaks, mends, why) in [
        (
            "UPDATE payment_refund SET refund_id = 9 WHERE entry_key = $1",
            "UPDATE payment_refund SET refund_id = 1 WHERE entry_key = $1",
            "ROW_OF_ANOTHER_REFUND",
        ),
        (
            "UPDATE payment_refund SET payment_id = 9 WHERE entry_key = $1",
            "UPDATE payment_refund SET payment_id = 1 WHERE entry_key = $1",
            "ROW_OF_ANOTHER_REFUND",
        ),
        (
            "UPDATE payment_refund SET debit_request_id = 'payment-9-decrease' WHERE entry_key = $1",
            "UPDATE payment_refund SET debit_request_id = 'payment-1-decrease' WHERE entry_key = $1",
            "DEBIT_NOT_OF_THE_PAYMENT",
        ),
        (
            "UPDATE payment_refund SET amount = amount + 1 WHERE entry_key = $1",
            "UPDATE payment_refund SET amount = amount - 1 WHERE entry_key = $1",
            "ENTRY_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE payment_refund SET fee = fee + 1 WHERE entry_key = $1",
            "UPDATE payment_refund SET fee = fee - 1 WHERE entry_key = $1",
            "ENTRY_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE payment_refund SET payer_id = payer_id + 1 WHERE entry_key = $1",
            "UPDATE payment_refund SET payer_id = payer_id - 1 WHERE entry_key = $1",
            "ENTRY_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE payment_refund SET merchant_id = merchant_id + 1 WHERE entry_key = $1",
            "UPDATE payment_refund SET merchant_id = merchant_id - 1 WHERE entry_key = $1",
            "ENTRY_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE payment_refund SET after_payout = true WHERE entry_key = $1",
            "UPDATE payment_refund SET after_payout = false WHERE entry_key = $1",
            "ENTRY_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE ledger_line SET amount = -9223372036854775808 WHERE entry_key = $1 AND account_type = 'WALLET'",
            "UPDATE ledger_line SET amount = -4000 WHERE entry_key = $1 AND account_type = 'WALLET'",
            "ENTRY_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE ledger_line SET amount = -amount WHERE entry_key = $1",
            "UPDATE ledger_line SET amount = -amount WHERE entry_key = $1",
            "ENTRY_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE ledger_line SET currency = 'USD' WHERE entry_key = $1 AND account_type = 'FEE_REVENUE'",
            "UPDATE ledger_line SET currency = 'KRW' WHERE entry_key = $1 AND account_type = 'FEE_REVENUE'",
            "ENTRY_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE ledger_line SET account_type = 'MERCHANT_RECEIVABLES' WHERE entry_key = $1 AND account_type = 'MERCHANT_PAYABLES'",
            "UPDATE ledger_line SET account_type = 'MERCHANT_PAYABLES' WHERE entry_key = $1 AND account_type = 'MERCHANT_RECEIVABLES'",
            "ENTRY_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE ledger_line SET account_owner = account_owner || '1' WHERE entry_key = $1 AND account_type = 'WALLET'",
            "UPDATE ledger_line SET account_owner = left(account_owner, -1) WHERE entry_key = $1 AND account_type = 'WALLET'",
            "ENTRY_NOT_OF_THE_REFUND",
        ),
        (
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ($1, 'BANK', '', 1)",
            "DELETE FROM ledger_line WHERE entry_key = $1 AND account_type = 'BANK'",
            "ENTRY_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE ledger_command SET result = 'FAILED' WHERE business_id = $1",
            "UPDATE ledger_command SET result = 'RECORDED' WHERE business_id = $1",
            "COMMAND_OF_ANOTHER_RESULT",
        ),
        (
            "UPDATE ledger_command SET entry_keys = '{}' WHERE business_id = $1",
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id] WHERE business_id = $1",
            "COMMAND_OF_ANOTHER_RESULT",
        ),
        (
            "UPDATE ledger_command SET entry_keys = ARRAY['other'] WHERE business_id = $1",
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id] WHERE business_id = $1",
            "COMMAND_OF_ANOTHER_RESULT",
        ),
        (
            "UPDATE ledger_command SET fingerprint = 'x' || fingerprint WHERE business_id = $1",
            "UPDATE ledger_command SET fingerprint = substr(fingerprint, 2) WHERE business_id = $1",
            "COMMAND_OF_OTHER_CONTENT",
        ),
        (
            "UPDATE ledger_command SET fingerprint_version = 2 WHERE business_id = $1",
            "UPDATE ledger_command SET fingerprint_version = 1 WHERE business_id = $1",
            "COMMAND_OF_OTHER_CONTENT",
        ),
        (
            "UPDATE ledger_command SET operation = 'REFUND' WHERE business_id = $1",
            "UPDATE ledger_command SET operation = 'PAYMENT_REFUND' WHERE business_id = $1",
            "COMMAND_OF_OTHER_CONTENT",
        ),
        (
            "UPDATE outlast_event SET payload = payload || '{\"amount\": 4001}' WHERE payload->>'requestId' = $1",
            "UPDATE outlast_event SET payload = payload || '{\"amount\": 4000}' WHERE payload->>'requestId' = $1",
            "EVENT_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE outlast_event SET payload = payload || '{\"refundedRequestId\": \"other\"}' WHERE payload->>'requestId' = $1",
            "UPDATE outlast_event SET payload = payload || '{\"refundedRequestId\": \"payment-1-decrease\"}' WHERE payload->>'requestId' = $1",
            "EVENT_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE outlast_event SET payload = payload || jsonb_build_object('kept', $1::text, 'requestId', 'other') WHERE payload->>'requestId' = $1",
            "UPDATE outlast_event SET payload = (payload - 'kept') || jsonb_build_object('requestId', $1::text) WHERE payload->>'kept' = $1",
            "EVENT_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE outlast_event SET event_type = 'wallet-paid' WHERE payload->>'requestId' = $1",
            "UPDATE outlast_event SET event_type = 'wallet-refunded' WHERE payload->>'requestId' = $1",
            "EVENT_NOT_OF_THE_REFUND",
        ),
        (
            "UPDATE outlast_event SET stream_id = '1' || stream_id WHERE payload->>'requestId' = $1",
            "UPDATE outlast_event SET stream_id = substr(stream_id, 2) WHERE payload->>'requestId' = $1",
            "EVENT_NOT_OF_THE_REFUND",
        ),
    ] {
        owner_runs(&money, breaks, &paid.key(1)).await;
        assert_eq!(reason(&money, 1, 1).await, why, "{breaks}");
        assert_eq!(record(&money, 1, 2).await, agreed(2), "{breaks}");
        owner_runs(&money, mends, &paid.key(1)).await;
        assert_eq!(record(&money, 1, 1).await, agreed(1), "{mends}");
    }
}

#[tokio::test]
async fn a_side_that_no_line_shows_is_still_confirmed_by_the_command() {
    let money = Money::start().await;
    let paid = paid(&money, 1).await;
    done(
        &money,
        DECIDED_BY_THE_LEDGER,
        &paid.asks(1, 100, 100, false),
    )
    .await;
    owner_runs(
        &money,
        "UPDATE payment_refund SET after_payout = true WHERE entry_key = $1",
        &paid.key(1),
    )
    .await;

    assert_eq!(reason(&money, 1, 1).await, "COMMAND_OF_OTHER_CONTENT");
}

#[tokio::test]
async fn a_refund_that_lost_a_record_disagrees_and_carries_the_records_that_are_left() {
    let money = Money::start().await;
    let paid = paid(&money, 1).await;
    for refund in [1, 2, 3, 4] {
        done(
            &money,
            DECIDED_BY_THE_LEDGER,
            &paid.asks(refund, 1000, 30, true),
        )
        .await;
    }

    owner_runs(
        &money,
        "DELETE FROM outlast_event WHERE payload->>'requestId' = $1",
        &paid.key(1),
    )
    .await;
    assert_eq!(reason(&money, 1, 1).await, "NO_EVENT");
    owner_runs(
        &money,
        "DELETE FROM ledger_command WHERE business_id = $1",
        &paid.key(1),
    )
    .await;
    assert_eq!(reason(&money, 1, 1).await, "NO_COMMAND");
    let told = record(&money, 1, 1).await;
    let evidence = &told["evidence"];
    assert_eq!(evidence["command"], Value::Null, "{told}");
    assert_eq!(evidence["event"], Value::Null, "{told}");
    let mut row = evidence["refund"].clone();
    assert!(row["recordedAt"].take().is_string(), "{told}");
    assert_eq!(
        row,
        json!({
            "entryKey": paid.key(1),
            "paymentId": "1",
            "refundId": "1",
            "debitRequestId": paid.debit,
            "payerId": paid.payer,
            "merchantId": paid.merchant,
            "amount": 1000,
            "fee": 30,
            "afterPayout": false,
            "askedAfterPayout": true,
            "recordedAt": null,
        })
    );
    owner_runs(
        &money,
        "DELETE FROM payment_refund WHERE entry_key = $1",
        &paid.key(1),
    )
    .await;
    assert_eq!(reason(&money, 1, 1).await, "NO_REFUND_ROW");
    let told = record(&money, 1, 1).await;
    assert_eq!(told["evidence"]["refund"], Value::Null, "{told}");
    assert_eq!(told["evidence"]["entry"]["lineCount"], 3);
    assert_eq!(
        told["evidence"]["entry"]["lines"],
        json!([
            {"accountType": "MERCHANT_PAYABLES", "accountOwner": paid.merchant, "currency": "KRW", "amount": 970},
            {"accountType": "FEE_REVENUE", "accountOwner": "", "currency": "KRW", "amount": 30},
            {"accountType": "WALLET", "accountOwner": paid.payer, "currency": "KRW", "amount": -1000},
        ])
    );

    for refund in [2, 4] {
        for sql in [
            "DELETE FROM payment_refund WHERE entry_key = $1",
            "DELETE FROM ledger_fact WHERE entry_key = $1",
            "DELETE FROM ledger_line WHERE entry_key = $1",
            "DELETE FROM ledger_entry WHERE entry_key = $1",
        ] {
            owner_runs(&money, sql, &paid.key(refund)).await;
        }
    }
    assert_eq!(reason(&money, 1, 2).await, "NO_ENTRY");
    let told = record(&money, 1, 2).await;
    let evidence = &told["evidence"];
    assert_eq!(evidence["entry"], Value::Null, "{told}");
    assert_eq!(evidence["command"]["operation"], "PAYMENT_REFUND");
    assert_eq!(evidence["command"]["caller"], CALLER);
    assert_eq!(evidence["command"]["entryKeys"], json!([paid.key(2)]));
    assert_eq!(evidence["event"]["requestId"], paid.key(2));
    assert_eq!(evidence["event"]["membershipId"], paid.payer.as_str());
    assert_eq!(evidence["event"]["debitRequestId"], paid.debit.as_str());
    assert_eq!(evidence["event"]["amount"], 1000);
    let without_command = "DELETE FROM ledger_command WHERE business_id = $1";
    let without_event = "DELETE FROM outlast_event WHERE payload->>'requestId' = $1";
    for (refund, first, last) in [
        (2, without_command, without_event),
        (4, without_event, without_command),
    ] {
        owner_runs(&money, first, &paid.key(refund)).await;
        assert_eq!(reason(&money, 1, refund).await, "NO_ENTRY");
        owner_runs(&money, last, &paid.key(refund)).await;
        assert_eq!(record(&money, 1, refund).await, nothing(1, refund));
    }

    owner_runs(
        &money,
        "DELETE FROM ledger_line WHERE entry_key = $1 AND account_type = 'FEE_REVENUE'",
        &paid.key(3),
    )
    .await;
    assert_eq!(reason(&money, 1, 3).await, "ENTRY_NOT_OF_THE_REFUND");
    owner_runs(
        &money,
        "DELETE FROM ledger_line WHERE entry_key = $1",
        &paid.key(3),
    )
    .await;
    assert_eq!(reason(&money, 1, 3).await, "ENTRY_NOT_OF_THE_REFUND");
}

#[tokio::test]
async fn a_refund_kept_under_the_key_of_another_is_not_told_as_nothing() {
    let money = Money::start().await;
    let paid = paid(&money, 1).await;
    done(
        &money,
        DECIDED_BY_THE_LEDGER,
        &paid.asks(1, 1000, 30, false),
    )
    .await;
    owner_runs(
        &money,
        "UPDATE payment_refund SET refund_id = 2 WHERE entry_key = $1",
        &paid.key(1),
    )
    .await;

    for refund in [1, 2] {
        assert_eq!(
            reason(&money, 1, refund).await,
            "ROW_OF_ANOTHER_REFUND",
            "{refund}"
        );
        let told = record(&money, 1, refund).await;
        assert_eq!(told["evidence"]["refund"]["entryKey"], paid.key(1));
        assert_eq!(told["evidence"]["refund"]["refundId"], "2");
    }
}

#[tokio::test]
async fn the_evidence_of_a_refund_has_a_bound_and_counts_what_it_leaves_out() {
    let money = Money::start().await;
    let paid = paid(&money, 1).await;
    done(
        &money,
        DECIDED_BY_THE_LEDGER,
        &paid.asks(1, 1000, 30, false),
    )
    .await;
    for sql in [
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         SELECT $1, 'BANK', '', CASE WHEN n % 2 = 0 THEN 1 ELSE -1 END FROM generate_series(1, 1000) n",
        "UPDATE ledger_command SET entry_keys = ARRAY(SELECT repeat('k', 1000) FROM generate_series(1, 1000)) \
         WHERE business_id = $1",
    ] {
        owner_runs(&money, sql, &paid.key(1)).await;
    }

    let told = record(&money, 1, 1).await;
    let evidence = &told["evidence"];
    assert_eq!(evidence["entry"]["lineCount"], 1003);
    assert_eq!(evidence["entry"]["lines"].as_array().unwrap().len(), 4);
    assert_eq!(evidence["command"]["entryKeyCount"], 1000);
    let keys = evidence["command"]["entryKeys"].as_array().unwrap();
    assert_eq!(keys.len(), 4);
    assert_eq!(keys[0].as_str().unwrap().len(), 255);
    assert!(told.to_string().len() < 4_000);
}

#[tokio::test]
async fn only_the_service_of_the_payments_may_ask_and_only_for_a_bounded_number_of_refunds() {
    let money = Money::start().await;
    let refunds = |count: i64| (1..=count).map(|refund| (7, refund)).collect::<Vec<_>>();
    let one = asked(&refunds(1));
    for caller in ["wallet-service", "remittance-service", "money-service"] {
        let (status, refused) = sent(&money, caller, RECORDS, &one).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "PAYMENTS_NOT_FOR_THIS_SERVICE");
    }
    let (status, refused) = money.post_json(RECORDS, &one.to_string()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "SERVICE_NOT_NAMED");
    let named = |payment: Value, refund: Value| json!({"refunds": [{"paymentId": payment, "refundId": refund}]});
    for wrong in [
        json!({}),
        json!({"refunds": null}),
        json!({"refunds": "refund:7:1"}),
        json!({"refunds": []}),
        json!({"refunds": ["refund:7:1"]}),
        json!({"refunds": [{"paymentId": "7"}]}),
        json!({"refunds": [{"refundId": "7"}]}),
        named(json!(7), json!(1)),
        named(json!("7"), json!(null)),
        named(json!("07"), json!("1")),
        named(json!("7"), json!("01")),
        named(json!("-7"), json!("1")),
        named(json!("7"), json!("-1")),
        named(json!("7"), json!("")),
        named(json!("7"), json!("1:1")),
        named(json!("9223372036854775808"), json!("1")),
        asked(&[(7, 1), (8, 1), (7, 1)]),
        asked(&refunds(201)),
    ] {
        let (status, refused) = sent(&money, CALLER, RECORDS, &wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong} {refused}");
        assert_eq!(refused["error"], "INVALID_REFUNDS", "{wrong}");
    }
    let most = read(&money, &refunds(200)).await;
    let told: BTreeSet<&str> = most["refunds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|refund| refund["refundId"].as_str().unwrap())
        .collect();
    assert_eq!(told.len(), 200);
    assert_eq!(most["payments"], json!([total(7, 0, 0, 0, false)]));
}

#[tokio::test]
async fn an_answer_sees_a_refund_whole_and_in_its_total_or_not_at_all_while_it_is_committed() {
    let money = Money::start().await;
    let paid = paid(&money, 1).await;
    let asked: Vec<(i64, i64)> = (1..=60).map(|refund| (1, refund)).collect();
    let refunded_all = AtomicBool::new(false);
    let refunding = async {
        for (_, refund) in &asked {
            done(
                &money,
                DECIDED_BY_THE_LEDGER,
                &paid.asks(*refund, 100, 3, false),
            )
            .await;
        }
        refunded_all.store(true, Ordering::SeqCst);
    };
    let asking = async {
        let mut seen_in_part = 0;
        loop {
            let ended = refunded_all.load(Ordering::SeqCst);
            let answer = read(&money, &asked).await;
            let told = |name: &str| {
                answer["refunds"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|refund| refund["records"] == name)
                    .count()
            };
            let (refunded, absent) = (told("REFUNDED"), told("NOTHING"));
            assert_eq!(refunded + absent, asked.len(), "{answer}");
            let count = i64::try_from(refunded).unwrap();
            assert_eq!(
                answer["payments"],
                json!([total(1, count, count * 100, count * 3, false)])
            );
            seen_in_part += usize::from(refunded > 0 && absent > 0);
            if ended {
                assert_eq!(refunded, asked.len());
                return seen_in_part;
            }
        }
    };
    let ((), seen_in_part) = tokio::join!(refunding, asking);
    assert!(seen_in_part > 0);
}

#[tokio::test]
async fn a_refund_that_is_not_committed_is_not_told() {
    let money = Money::start().await;
    let paid = paid(&money, 1).await;
    let mut commands = money.owner.pool().begin().await.unwrap();
    sqlx::query("LOCK TABLE ledger_command IN SHARE MODE")
        .execute(&mut *commands)
        .await
        .unwrap();
    let waits = async {
        while !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE NOT granted AND relation = 'ledger_command'::regclass)",
        )
        .fetch_one(money.owner.pool())
        .await
        .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let told = read(&money, &[(1, 1)]).await;
        commands.commit().await.unwrap();
        told
    };
    let body = paid.asks(1, 1000, 30, false);
    let (_, while_open) = tokio::join!(done(&money, DECIDED_BY_THE_LEDGER, &body), waits);

    assert_eq!(while_open["refunds"], json!([nothing(1, 1)]));
    assert_eq!(while_open["payments"], json!([total(1, 0, 0, 0, false)]));
    let answer = read(&money, &[(1, 1)]).await;
    assert_eq!(
        answer["refunds"],
        json!([paid.told(1, 1000, 30, false, json!(false))])
    );
    assert_eq!(answer["payments"], json!([total(1, 1, 1000, 30, false)]));
}

#[tokio::test]
async fn the_question_finds_every_record_by_an_index() {
    let money = Money::start().await;
    let mut session = money.database.pool().acquire().await.unwrap();
    sqlx::query("SET enable_seqscan = off")
        .execute(&mut *session)
        .await
        .unwrap();
    for question in [RECORDS_OF, TOTALS_OF, COMMANDS_OF] {
        let plan: Vec<String> =
            sqlx::raw_sql(AssertSqlSafe(format!("EXPLAIN (GENERIC_PLAN) {question}")))
                .fetch_all(&mut *session)
                .await
                .unwrap()
                .iter()
                .map(|row| sqlx::Row::get(row, 0))
                .collect();
        let plan = plan.join("\n");
        assert!(plan.contains("Index"), "{plan}");
        assert!(!plan.contains("Seq Scan"), "{plan}");
    }
    sqlx::query("RESET enable_seqscan")
        .execute(&mut *session)
        .await
        .unwrap();
}
