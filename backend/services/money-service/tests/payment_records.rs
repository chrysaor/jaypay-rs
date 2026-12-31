mod support;

use std::sync::atomic::{AtomicBool, Ordering};

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member, new_request_id, payment_body};

const CALLER: &str = "payment-service";
const RECORDS: &str = "/ledger/payment-records";
const PRICE: i64 = 300;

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

async fn done(money: &Money, caller: &str, path: &str, body: &Value) -> Value {
    let (status, answer) = sent(money, caller, path, body).await;
    assert_eq!(status, StatusCode::OK, "{path} {answer}");
    answer
}

async fn paid(money: &Money, id: &str, payer: &str, merchant: &str, fee: i64) -> Value {
    let body = payment_body(id, payer, merchant, PRICE, &fee.to_string());
    done(
        money,
        CALLER,
        "/money/decrease",
        &serde_json::from_str(&body).unwrap(),
    )
    .await
}

async fn voided(money: &Money, id: &str, payer: &str) -> Value {
    let body = json!({"requestId": id, "targetMembershipId": payer, "amount": PRICE});
    done(money, CALLER, "/money/decrease/void", &body).await
}

async fn records(money: &Money, ids: &[&str]) -> Vec<Value> {
    let answer = done(money, CALLER, RECORDS, &json!({"debitRequestIds": ids})).await;
    assert!(answer["readAt"].is_string() && answer["watermark"].is_string());
    answer["payments"].as_array().unwrap().clone()
}

async fn record(money: &Money, id: &str) -> Value {
    let mut found = records(money, &[id]).await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["debitRequestId"], id);
    found.remove(0)
}

fn told(id: &str, records: &str, payer: &str, merchant: Option<&str>, fee: Option<i64>) -> Value {
    json!({
        "debitRequestId": id,
        "records": records,
        "payerId": payer,
        "merchantId": merchant,
        "price": PRICE,
        "fee": fee,
        "currency": "KRW",
        "evidence": null,
        "payout": null,
    })
}

fn nothing(id: &str) -> Value {
    json!({
        "debitRequestId": id,
        "records": "NOTHING",
        "payerId": null,
        "merchantId": null,
        "price": null,
        "fee": null,
        "currency": null,
        "evidence": null,
        "payout": null,
    })
}

async fn reason(money: &Money, id: &str) -> String {
    let told = record(money, id).await;
    assert_eq!(told["records"], "DISAGREES", "{told}");
    for field in ["payerId", "merchantId", "price", "fee", "currency"] {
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

async fn posted(money: &Money, key: &str, lines: &[(&str, &str, i64)]) {
    let mut entry = money.owner.pool().begin().await.unwrap();
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
        .bind(key)
        .execute(&mut *entry)
        .await
        .unwrap();
    for (account, owner, amount) in lines {
        sqlx::query(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ($1, $2, $3, $4)",
        )
        .bind(key)
        .bind(account)
        .bind(owner)
        .bind(amount)
        .execute(&mut *entry)
        .await
        .unwrap();
    }
    entry.commit().await.unwrap();
}

#[tokio::test]
async fn a_debit_tells_the_payer_the_merchant_the_price_and_the_fee_also_when_the_fee_is_nothing_or_all()
 {
    let money = Money::start().await;
    let (payer, merchant) = (money.member_with_balance(5000).await, new_member());
    let ids = [
        ("payment-1-decrease", 9),
        ("payment-2-decrease", 0),
        ("payment-3-decrease", PRICE),
    ];
    for (id, fee) in ids {
        for _ in 0..2 {
            paid(&money, id, &payer, &merchant, fee).await;
        }
    }

    for _ in 0..2 {
        assert_eq!(
            records(&money, &ids.map(|(id, _)| id)).await,
            ids.map(|(id, fee)| told(id, "DEBITED", &payer, Some(&merchant), Some(fee)))
        );
    }
    assert_eq!(money.balance_of(&payer).await, 5000 - 3 * PRICE);
}

#[tokio::test]
async fn a_debit_refused_or_void_or_never_asked_is_told_as_the_ledger_ended_it() {
    let money = Money::start().await;
    let (rich, poor) = (
        money.member_with_balance(5000).await,
        money.member_with_balance(100).await,
    );
    let merchant = new_member();
    let refused = "payment-1-decrease";
    paid(&money, refused, &poor, &merchant, 9).await;
    let void = "payment-2-decrease";
    voided(&money, void, &rich).await;
    let (refused_first, paid_late, paid_first) = (
        "payment-3-decrease",
        "payment-4-decrease",
        "payment-5-decrease",
    );
    paid(&money, refused_first, &poor, &merchant, 9).await;
    assert_eq!(
        voided(&money, refused_first, &poor).await["outcome"],
        "FAILED"
    );
    assert_eq!(voided(&money, paid_late, &rich).await["outcome"], "VOIDED");
    paid(&money, paid_late, &rich, &merchant, 9).await;
    paid(&money, paid_first, &rich, &merchant, 9).await;
    assert_eq!(
        voided(&money, paid_first, &rich).await["outcome"],
        "APPLIED"
    );
    let unknown = "payment-6-decrease";

    assert_eq!(
        records(
            &money,
            &[unknown, paid_first, paid_late, refused_first, void, refused]
        )
        .await,
        [
            told(refused, "FAILED", &poor, None, None),
            told(void, "VOIDED", &rich, None, None),
            told(refused_first, "FAILED", &poor, None, None),
            told(paid_late, "VOIDED", &rich, None, None),
            told(paid_first, "DEBITED", &rich, Some(&merchant), Some(9)),
            nothing(unknown),
        ]
    );
    assert_eq!(money.balance_of(&rich).await, 5000 - PRICE);
}

#[tokio::test]
async fn a_debit_whose_records_do_not_tell_one_payment_disagrees_and_says_why() {
    let money = Money::start().await;
    let (payer, merchant) = (money.member_with_balance(5000).await, new_member());
    let (id, other) = ("payment-1-decrease", "payment-2-decrease");
    for paid_id in [id, other] {
        paid(&money, paid_id, &payer, &merchant, 9).await;
    }
    let agreed = told(id, "DEBITED", &payer, Some(&merchant), Some(9));
    for (breaks, mends, why) in [
        (
            "UPDATE ledger_command SET entry_keys = ARRAY['other'] WHERE business_id = $1",
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id] WHERE business_id = $1",
            "COMMAND_OF_ANOTHER_RESULT",
        ),
        (
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id, NULL] WHERE business_id = $1",
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id] WHERE business_id = $1",
            "COMMAND_OF_ANOTHER_RESULT",
        ),
        (
            "UPDATE ledger_command SET result = 'FAILED' WHERE business_id = $1",
            "UPDATE ledger_command SET result = 'SUCCEEDED' WHERE business_id = $1",
            "COMMAND_OF_ANOTHER_RESULT",
        ),
        (
            "UPDATE ledger_command SET fingerprint_version = 2 WHERE business_id = $1",
            "UPDATE ledger_command SET fingerprint_version = 1 WHERE business_id = $1",
            "COMMAND_OF_OTHER_CONTENT",
        ),
        (
            "UPDATE ledger_command SET fingerprint = 'x' || fingerprint WHERE business_id = $1",
            "UPDATE ledger_command SET fingerprint = substr(fingerprint, 2) WHERE business_id = $1",
            "COMMAND_OF_OTHER_CONTENT",
        ),
        (
            "UPDATE ledger_command SET operation = 'DEBIT_TO_BANK' WHERE business_id = $1",
            "UPDATE ledger_command SET operation = 'PAYMENT' WHERE business_id = $1",
            "ANOTHER_FLOW",
        ),
        (
            "UPDATE wallet_change SET amount = amount + 1 WHERE request_id = $1",
            "UPDATE wallet_change SET amount = amount - 1 WHERE request_id = $1",
            "ENTRY_NOT_OF_THE_PAYMENT",
        ),
        (
            "UPDATE wallet_change SET amount = -9223372036854775808 WHERE request_id = $1",
            "UPDATE wallet_change SET amount = 300 WHERE request_id = $1",
            "WALLET_CHANGE_NOT_OF_A_DEBIT",
        ),
        (
            "UPDATE wallet_change SET change_type = 'INCREASE' WHERE request_id = $1",
            "UPDATE wallet_change SET change_type = 'DECREASE' WHERE request_id = $1",
            "WALLET_CHANGE_NOT_OF_A_DEBIT",
        ),
        (
            "UPDATE wallet_change SET status = 'PENDING' WHERE request_id = $1",
            "UPDATE wallet_change SET status = 'SUCCEEDED' WHERE request_id = $1",
            "WALLET_CHANGE_NOT_OF_A_DEBIT",
        ),
        (
            "UPDATE wallet_change SET membership_id = membership_id + 1 WHERE request_id = $1",
            "UPDATE wallet_change SET membership_id = membership_id - 1 WHERE request_id = $1",
            "ENTRY_NOT_OF_THE_PAYMENT",
        ),
        (
            "UPDATE ledger_line SET currency = 'USD' WHERE entry_key = $1 AND account_type = 'FEE_REVENUE'",
            "UPDATE ledger_line SET currency = 'KRW' WHERE entry_key = $1 AND account_type = 'FEE_REVENUE'",
            "ENTRY_NOT_OF_THE_PAYMENT",
        ),
        (
            "UPDATE ledger_line SET amount = -9223372036854775808 WHERE entry_key = $1 AND account_type = 'FEE_REVENUE'",
            "UPDATE ledger_line SET amount = -9 WHERE entry_key = $1 AND account_type = 'FEE_REVENUE'",
            "ENTRY_NOT_OF_THE_PAYMENT",
        ),
        (
            "UPDATE ledger_line SET account_type = 'BANK' WHERE entry_key = $1 AND account_type = 'MERCHANT_PAYABLES'",
            "UPDATE ledger_line SET account_type = 'MERCHANT_PAYABLES' WHERE entry_key = $1 AND account_type = 'BANK'",
            "ENTRY_NOT_OF_THE_PAYMENT",
        ),
        (
            "UPDATE ledger_line SET account_owner = account_owner || '1' WHERE entry_key = $1 AND account_type = 'MERCHANT_PAYABLES'",
            "UPDATE ledger_line SET account_owner = left(account_owner, -1) WHERE entry_key = $1 AND account_type = 'MERCHANT_PAYABLES'",
            "ENTRY_NOT_OF_THE_PAYMENT",
        ),
        (
            "UPDATE outlast_event SET payload = payload || '{\"amount\": 301}' WHERE payload->>'requestId' = $1",
            "UPDATE outlast_event SET payload = payload || '{\"amount\": 300}' WHERE payload->>'requestId' = $1",
            "EVENT_NOT_OF_THE_PAYMENT",
        ),
        (
            "UPDATE outlast_event SET payload = payload || '{\"merchantId\": \"1\"}' || jsonb_build_object('kept', payload->>'merchantId') WHERE payload->>'requestId' = $1",
            "UPDATE outlast_event SET payload = (payload - 'kept') || jsonb_build_object('merchantId', payload->>'kept') WHERE payload->>'requestId' = $1",
            "EVENT_NOT_OF_THE_PAYMENT",
        ),
        (
            "UPDATE outlast_event SET stream_id = '1' || stream_id WHERE payload->>'requestId' = $1",
            "UPDATE outlast_event SET stream_id = substr(stream_id, 2) WHERE payload->>'requestId' = $1",
            "EVENT_NOT_OF_THE_PAYMENT",
        ),
    ] {
        owner_runs(&money, breaks, id).await;
        assert_eq!(reason(&money, id).await, why, "{breaks}");
        assert_eq!(
            record(&money, other).await,
            told(other, "DEBITED", &payer, Some(&merchant), Some(9))
        );
        owner_runs(&money, mends, id).await;
        assert_eq!(record(&money, id).await, agreed, "{mends}");
    }
}

#[tokio::test]
async fn a_fee_split_that_the_command_does_not_name_disagrees_although_the_entry_balances() {
    let money = Money::start().await;
    let (payer, merchant) = (money.member_with_balance(5000).await, new_member());
    let id = "payment-1-decrease";
    paid(&money, id, &payer, &merchant, 9).await;
    owner_runs(
        &money,
        "UPDATE ledger_line SET amount = CASE account_type WHEN 'FEE_REVENUE' THEN -10 ELSE -290 END \
         WHERE entry_key = $1 AND amount < 0",
        id,
    )
    .await;
    assert_eq!(reason(&money, id).await, "COMMAND_OF_OTHER_CONTENT");
}

#[tokio::test]
async fn a_debit_that_lost_a_record_disagrees_and_carries_the_records_that_are_left() {
    let money = Money::start().await;
    let (payer, merchant) = (money.member_with_balance(5000).await, new_member());
    let id = "payment-1-decrease";
    paid(&money, id, &payer, &merchant, 9).await;

    owner_runs(
        &money,
        "DELETE FROM ledger_command WHERE business_id = $1",
        id,
    )
    .await;
    let without_command = record(&money, id).await;
    let evidence = &without_command["evidence"];
    assert_eq!(evidence["reason"], "NO_COMMAND", "{without_command}");
    assert_eq!(evidence["commands"], json!([]));
    assert_eq!(evidence["walletChange"]["changeType"], "DECREASE");
    assert_eq!(evidence["walletChange"]["status"], "SUCCEEDED");
    assert_eq!(evidence["walletChange"]["membershipId"], payer.as_str());
    assert_eq!(evidence["walletChange"]["amount"], PRICE);
    assert!(evidence["walletChange"]["requestedAt"].is_string());
    assert_eq!(evidence["entry"]["lineCount"], 3);
    assert_eq!(
        evidence["entry"]["lines"],
        json!([
            {"accountType": "WALLET", "accountOwner": payer, "currency": "KRW", "amount": PRICE},
            {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "currency": "KRW", "amount": -291},
            {"accountType": "FEE_REVENUE", "accountOwner": "", "currency": "KRW", "amount": -9},
        ])
    );
    assert_eq!(evidence["event"]["membershipId"], payer.as_str());
    assert_eq!(evidence["event"]["merchantId"], merchant.as_str());
    assert_eq!(evidence["event"]["amount"], PRICE);

    owner_runs(
        &money,
        "DELETE FROM wallet_change WHERE request_id = $1",
        id,
    )
    .await;
    assert_eq!(reason(&money, id).await, "NO_WALLET_CHANGE");
    owner_runs(
        &money,
        "DELETE FROM outlast_event WHERE payload->>'requestId' = $1",
        id,
    )
    .await;
    let orphan = record(&money, id).await;
    assert_eq!(orphan["evidence"]["reason"], "NO_WALLET_CHANGE", "{orphan}");
    assert_eq!(orphan["evidence"]["walletChange"], Value::Null);
    assert_eq!(orphan["evidence"]["event"], Value::Null);
    assert_eq!(orphan["evidence"]["entry"]["lineCount"], 3);

    let without_entry = "payment-2-decrease";
    paid(&money, without_entry, &payer, &merchant, 9).await;
    for sql in [
        "DELETE FROM ledger_fact WHERE entry_key = $1",
        "DELETE FROM ledger_line WHERE entry_key = $1",
        "DELETE FROM ledger_entry WHERE entry_key = $1",
    ] {
        owner_runs(&money, sql, without_entry).await;
    }
    assert_eq!(reason(&money, without_entry).await, "NO_ENTRY");
}

#[tokio::test]
async fn a_debit_refused_or_void_that_left_a_movement_disagrees() {
    let money = Money::start().await;
    let payer = money.member_with_balance(100).await;
    let merchant = new_member();
    let (refused, void) = ("payment-1-decrease", "payment-2-decrease");
    paid(&money, refused, &payer, &merchant, 0).await;
    voided(&money, void, &payer).await;

    for id in [refused, void] {
        posted(
            &money,
            id,
            &[
                ("WALLET", &payer, PRICE),
                ("MERCHANT_PAYABLES", &merchant, -PRICE),
            ],
        )
        .await;
        assert_eq!(reason(&money, id).await, "ENTRY_NOT_EXPECTED", "{id}");
    }
    for (sql, why) in [
        (
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id] WHERE business_id = $1",
            "COMMAND_OF_ANOTHER_RESULT",
        ),
        (
            "UPDATE ledger_command SET entry_keys = '{}', result = 'SUCCEEDED' WHERE business_id = $1",
            "COMMAND_OF_ANOTHER_RESULT",
        ),
        (
            "DELETE FROM ledger_command WHERE business_id = $1",
            "NO_COMMAND",
        ),
    ] {
        for id in [refused, void] {
            owner_runs(&money, sql, id).await;
            assert_eq!(reason(&money, id).await, why, "{id} {sql}");
        }
    }
}

#[tokio::test]
async fn a_void_that_names_another_amount_than_the_change_disagrees() {
    let money = Money::start().await;
    let payer = money.member_with_balance(5000).await;
    let (void, debited) = ("payment-1-decrease", "payment-2-decrease");
    voided(&money, void, &payer).await;
    paid(&money, debited, &payer, &new_member(), 9).await;
    voided(&money, debited, &payer).await;
    owner_runs(
        &money,
        "UPDATE wallet_change SET amount = amount + 1 WHERE request_id = $1",
        void,
    )
    .await;
    owner_runs(
        &money,
        "UPDATE ledger_command SET result = 'VOIDED' WHERE scope = 'REVERSAL' AND business_id = $1",
        debited,
    )
    .await;

    assert_eq!(reason(&money, void).await, "COMMAND_OF_OTHER_CONTENT");
    let told = record(&money, debited).await;
    assert_eq!(told["evidence"]["reason"], "COMMAND_OF_ANOTHER_RESULT");
    let commands: Vec<_> = told["evidence"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|command| {
            (
                command["scope"].as_str().unwrap(),
                command["operation"].as_str().unwrap(),
                command["caller"].as_str().unwrap(),
                command["result"].as_str().unwrap(),
                command["entryKeyCount"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        commands,
        [
            ("CHANGE", "PAYMENT", CALLER, "SUCCEEDED", 1),
            ("REVERSAL", "REVERSAL", CALLER, "VOIDED", 0),
        ]
    );
}

#[tokio::test]
async fn a_debit_without_its_event_or_its_command_disagrees_however_old_it_is_and_whatever_its_fee()
{
    let money = Money::start().await;
    let (rich, poor) = (
        money.member_with_balance(5000).await,
        money.member_with_balance(100).await,
    );
    let merchant = new_member();
    let debits = [
        ("payment-1-decrease", 0),
        ("payment-2-decrease", 9),
        ("payment-3-decrease", PRICE),
    ];
    let (refused, void) = ("payment-4-decrease", "payment-5-decrease");
    for (id, fee) in debits {
        paid(&money, id, &rich, &merchant, fee).await;
    }
    paid(&money, refused, &poor, &merchant, 9).await;
    voided(&money, void, &rich).await;
    let ids = [debits[0].0, debits[1].0, debits[2].0, refused, void];
    for id in ids {
        owner_runs(
            &money,
            "UPDATE wallet_change SET requested_at = '2026-12-01T00:00:00Z' WHERE request_id = $1",
            id,
        )
        .await;
    }

    for (id, fee) in debits {
        assert_eq!(
            record(&money, id).await,
            told(id, "DEBITED", &rich, Some(&merchant), Some(fee))
        );
        owner_runs(
            &money,
            "DELETE FROM outlast_event WHERE payload->>'requestId' = $1",
            id,
        )
        .await;
        assert_eq!(reason(&money, id).await, "NO_EVENT", "{fee}");
    }
    assert_eq!(
        records(&money, &[refused, void]).await,
        [
            told(refused, "FAILED", &poor, None, None),
            told(void, "VOIDED", &rich, None, None),
        ]
    );
    for id in ids {
        owner_runs(
            &money,
            "DELETE FROM ledger_command WHERE business_id = $1",
            id,
        )
        .await;
        assert_eq!(reason(&money, id).await, "NO_COMMAND", "{id}");
    }
}

#[tokio::test]
async fn a_change_that_nothing_ties_to_a_payment_hides_its_member_and_its_amount() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let (remitted, void) = (new_request_id(), new_request_id());
    for (path, id) in [
        ("/money/decrease", &remitted),
        ("/money/decrease/void", &void),
    ] {
        let change = json!({"requestId": id, "targetMembershipId": member, "amount": 70});
        done(&money, "remittance-service", path, &change).await;
        owner_runs(
            &money,
            "DELETE FROM ledger_command WHERE business_id = $1",
            id,
        )
        .await;
    }

    for (id, status) in [(&remitted, "SUCCEEDED"), (&void, "VOIDED")] {
        assert_eq!(reason(&money, id).await, "NO_COMMAND");
        let told = record(&money, id).await;
        let change = &told["evidence"]["walletChange"];
        assert_eq!(change["changeType"], "DECREASE");
        assert_eq!(change["status"], status);
        assert!(change["requestedAt"].is_string());
        assert_eq!(change.get("membershipId"), Some(&Value::Null), "{told}");
        assert_eq!(change.get("amount"), Some(&Value::Null), "{told}");
        assert!(!told.to_string().contains(&member), "{told}");
    }
    let told = record(&money, &remitted).await;
    assert_eq!(told["evidence"]["entry"]["lineCount"], 2);
    assert_eq!(told["evidence"]["entry"]["lines"], json!([]));

    owner_runs(
        &money,
        "DELETE FROM wallet_change WHERE request_id = $1",
        &remitted,
    )
    .await;
    assert_eq!(reason(&money, &remitted).await, "NO_WALLET_CHANGE");
    let told = record(&money, &remitted).await;
    assert_eq!(told["evidence"]["entry"]["lineCount"], 2);
    assert_eq!(told["evidence"]["entry"]["lines"], json!([]));
}

#[tokio::test]
async fn a_hold_or_an_adjustment_with_the_lines_of_a_payment_is_not_told_as_a_debit() {
    let money = Money::start().await;
    let (payer, merchant) = (money.member_with_balance(1000).await, new_member());
    let (held, debited) = ("payment-1-decrease", "payment-2-decrease");
    let hold = json!({
        "holdKey": held,
        "accountType": "WALLET",
        "accountOwner": payer,
        "amount": PRICE,
        "expiresInSeconds": 600,
        "counterLines": [
            {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": 270},
            {"accountType": "FEE_REVENUE", "amount": 30}
        ]
    });
    done(&money, CALLER, "/ledger/holds", &hold).await;
    done(
        &money,
        CALLER,
        &format!("/ledger/holds/{held}/capture"),
        &json!({}),
    )
    .await;
    paid(&money, debited, &payer, &merchant, 30).await;
    let (status, adjusted) = money
        .send(
            money
                .client()
                .post(format!("{}/ledger/adjustment-requests", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-staff", "operator-kim")
                .body(
                    json!({
                        "requestId": new_request_id(),
                        "lines": [
                            {"accountType": "WALLET", "accountOwner": payer, "amount": 100},
                            {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": -97},
                            {"accountType": "FEE_REVENUE", "accountOwner": "", "amount": -3},
                        ],
                        "incident": "INC-8",
                        "reasonCode": "SYSTEM_FAULT",
                        "reason": "The merchant credit was missing",
                        "reference": "ticket 8",
                    })
                    .to_string(),
                ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{adjusted}");

    assert_eq!(
        records(&money, &[held, debited]).await,
        [
            nothing(held),
            told(debited, "DEBITED", &payer, Some(&merchant), Some(30))
        ]
    );
    for key in [
        format!("hold:{held}"),
        adjusted["entryKey"].as_str().unwrap().to_owned(),
    ] {
        let asked = json!({"debitRequestIds": [key]});
        let (status, refused) = sent(&money, CALLER, RECORDS, &asked).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    }
}

#[tokio::test]
async fn an_id_of_another_flow_disagrees_and_shows_neither_its_member_nor_its_amount() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let (remitted, void, increased, topped_up) = (
        new_request_id(),
        new_request_id(),
        new_request_id(),
        new_request_id(),
    );
    let change = |id: &str| json!({"requestId": id, "targetMembershipId": member, "amount": 70});
    let remittances = "remittance-service";
    for (path, id) in [
        ("/money/decrease", &remitted),
        ("/money/decrease/void", &void),
        ("/money/increase", &increased),
    ] {
        done(&money, remittances, path, &change(id)).await;
    }
    let top_up = json!({"membershipId": member, "amount": 70});
    let credit = format!("/ledger/top-ups/{topped_up}/credit");
    done(&money, "wallet-service", &credit, &top_up).await;

    for id in [&remitted, &void, &increased, &topped_up] {
        assert_eq!(reason(&money, id).await, "ANOTHER_FLOW");
        let told = record(&money, id).await;
        for hidden in ["walletChange", "entry", "event"] {
            assert_eq!(told["evidence"].get(hidden), Some(&Value::Null), "{told}");
        }
        assert_eq!(told["evidence"]["commands"].as_array().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn the_evidence_of_a_debit_has_a_bound_and_counts_what_it_leaves_out() {
    let money = Money::start().await;
    let (payer, merchant) = (money.member_with_balance(5000).await, new_member());
    let id = "payment-1-decrease";
    paid(&money, id, &payer, &merchant, 9).await;
    for sql in [
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         SELECT $1, 'BANK', '', CASE WHEN n % 2 = 0 THEN 1 ELSE -1 END FROM generate_series(1, 1000) n",
        "UPDATE ledger_command SET entry_keys = ARRAY(SELECT repeat('k', 1000) FROM generate_series(1, 1000)) \
         WHERE business_id = $1",
    ] {
        owner_runs(&money, sql, id).await;
    }

    let told = record(&money, id).await;
    let evidence = &told["evidence"];
    assert_eq!(evidence["entry"]["lineCount"], 1003);
    assert_eq!(evidence["entry"]["lines"].as_array().unwrap().len(), 4);
    let command = &evidence["commands"][0];
    assert_eq!(command["entryKeyCount"], 1000);
    let keys = command["entryKeys"].as_array().unwrap();
    assert_eq!(keys.len(), 4);
    assert_eq!(keys[0].as_str().unwrap().len(), 255);
    assert!(told.to_string().len() < 4_000);
}

#[tokio::test]
async fn only_the_service_of_the_payments_may_ask_and_only_for_a_bounded_number() {
    let money = Money::start().await;
    let ids = |count: usize| {
        (1..=count)
            .map(|payment| format!("payment-{payment}-decrease"))
            .collect::<Vec<_>>()
    };
    let one = json!({"debitRequestIds": ids(1)});
    for caller in ["wallet-service", "remittance-service", "money-service"] {
        let (status, refused) = sent(&money, caller, RECORDS, &one).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "PAYMENTS_NOT_FOR_THIS_SERVICE");
    }
    let (status, refused) = money.post_json(RECORDS, &one.to_string()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "SERVICE_NOT_NAMED");
    for wrong in [
        json!({}),
        json!({"debitRequestIds": null}),
        json!({"debitRequestIds": "payment-1-decrease"}),
        json!({"debitRequestIds": []}),
        json!({"debitRequestIds": ["payment-1-decrease", "payment-1-decrease"]}),
        json!({"debitRequestIds": [""]}),
        json!({"debitRequestIds": ids(201)}),
    ] {
        let (status, refused) = sent(&money, CALLER, RECORDS, &wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(refused["error"], "INVALID_DEBIT_REQUEST_IDS", "{wrong}");
    }
    let most = ids(200);
    let most: Vec<&str> = most.iter().map(String::as_str).collect();
    assert_eq!(records(&money, &most).await.len(), 200);
}

#[tokio::test]
async fn an_answer_sees_a_debit_whole_or_not_at_all_while_it_is_committed() {
    let money = Money::start().await;
    let (payer, merchant) = (money.member_with_balance(500_000).await, new_member());
    let ids: Vec<String> = (1..=60)
        .map(|payment| format!("payment-{payment}-decrease"))
        .collect();
    let asked: Vec<&str> = ids.iter().map(String::as_str).collect();
    let paid_all = AtomicBool::new(false);
    let paying = async {
        for id in &ids {
            paid(&money, id, &payer, &merchant, 9).await;
        }
        paid_all.store(true, Ordering::SeqCst);
    };
    let asking = async {
        let mut seen_in_part = 0;
        loop {
            let ended = paid_all.load(Ordering::SeqCst);
            let answer = records(&money, &asked).await;
            let told = |name: &str| {
                answer
                    .iter()
                    .filter(|payment| payment["records"] == name)
                    .count()
            };
            let (debited, absent) = (told("DEBITED"), told("NOTHING"));
            assert_eq!(debited + absent, ids.len(), "{answer:?}");
            seen_in_part += usize::from(debited > 0 && absent > 0);
            if ended {
                assert_eq!(debited, ids.len());
                return seen_in_part;
            }
        }
    };
    let ((), seen_in_part) = tokio::join!(paying, asking);
    assert!(seen_in_part > 0);
}

#[tokio::test]
async fn a_debit_that_is_not_committed_is_not_told() {
    let money = Money::start().await;
    let (payer, merchant) = (money.member_with_balance(5000).await, new_member());
    let id = "payment-1-decrease";
    let mut entries = money.owner.pool().begin().await.unwrap();
    sqlx::query("LOCK TABLE ledger_entry IN SHARE MODE")
        .execute(&mut *entries)
        .await
        .unwrap();
    let waits = async {
        while !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE NOT granted AND relation = 'ledger_entry'::regclass)",
        )
        .fetch_one(money.owner.pool())
        .await
        .unwrap()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let told = record(&money, id).await;
        entries.commit().await.unwrap();
        told
    };
    let (_, while_open) = tokio::join!(paid(&money, id, &payer, &merchant, 9), waits);

    assert_eq!(while_open, nothing(id));
    assert_eq!(
        record(&money, id).await,
        told(id, "DEBITED", &payer, Some(&merchant), Some(9))
    );
}

const ID: &str = "payment-71-decrease";
const FEE: i64 = 9;
const SENT: i64 = PRICE - FEE;

async fn paid_to(money: &Money) -> String {
    let (payer, merchant) = (money.member_with_balance(5000).await, new_member());
    paid(money, ID, &payer, &merchant, FEE).await;
    merchant
}

async fn payout_recorded(money: &Money, merchant: &str) {
    let body = json!({
        "paymentId": "71", "debitRequestId": ID, "merchantId": merchant, "amount": SENT,
    });
    done(money, CALLER, "/ledger/payouts", &body).await;
}

async fn payout_confirmed(money: &Money) {
    let body = json!({"paymentId": "71"});
    done(money, CALLER, "/ledger/payouts/confirm", &body).await;
}

async fn paid_twice(money: &Money, merchant: &str, transfer: &str) {
    let body = json!({
        "requestId": transfer, "paymentId": "71", "merchantId": merchant, "amount": SENT,
    });
    done(money, CALLER, "/ledger/bank-claims/paid-twice", &body).await;
}

async fn payout(money: &Money) -> Value {
    let told = record(money, ID).await;
    assert_eq!(told["records"], "DEBITED", "{told}");
    told["payout"].clone()
}

fn kept(merchant: &str, offset: i64, confirmed: bool, returned: bool, again: Value) -> Value {
    json!({
        "records": "KEPT",
        "merchantId": merchant,
        "amount": SENT,
        "offset": offset,
        "sent": SENT - offset,
        "fee": null,
        "sentBefore": 0,
        "confirmed": confirmed,
        "returned": returned,
        "paidAgain": again,
        "evidence": null,
    })
}

async fn payout_disagrees(money: &Money, reason: &str, key: &str) -> Value {
    let told = payout(money).await;
    assert_eq!(told["records"], "DISAGREES", "{told}");
    assert_eq!(told["evidence"]["reason"], reason, "{told}");
    assert_eq!(told["evidence"]["entryKey"], key, "{told}");
    for field in [
        "merchantId",
        "amount",
        "offset",
        "sent",
        "fee",
        "confirmed",
        "returned",
    ] {
        assert_eq!(told.get(field), Some(&Value::Null), "{field} of {told}");
    }
    assert_eq!(told["paidAgain"], json!([]), "{told}");
    told["evidence"]["entry"].clone()
}

async fn returned(money: &Money, amount: i64) {
    posted(
        money,
        "returned:payout:71",
        &[
            ("BANK_TRANSFER_CLEARING", "payout:71", -amount),
            ("BANK", "", amount),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_payout_is_told_as_it_is_recorded_confirmed_paid_again_recovered_and_returned() {
    let money = Money::start().await;
    let merchant = paid_to(&money).await;
    assert_eq!(payout(&money).await, Value::Null);

    payout_recorded(&money, &merchant).await;
    assert_eq!(
        payout(&money).await,
        kept(&merchant, 0, false, false, json!([]))
    );

    payout_confirmed(&money).await;
    assert_eq!(
        payout(&money).await,
        kept(&merchant, 0, true, false, json!([]))
    );

    let transfer = format!("payout-{}", new_request_id());
    paid_twice(&money, &merchant, &transfer).await;
    assert_eq!(
        payout(&money).await,
        kept(
            &merchant,
            0,
            true,
            false,
            json!([{"requestId": transfer, "recovered": false}])
        )
    );

    let recovery = json!({
        "requestId": transfer, "staff": "operator-kim", "reasonCode": "OTHER",
        "reason": "The merchant sent it back", "reference": "CASE-899",
    });
    done(&money, CALLER, "/ledger/bank-claims/recover", &recovery).await;
    returned(&money, SENT).await;
    assert_eq!(
        payout(&money).await,
        kept(
            &merchant,
            0,
            true,
            true,
            json!([{"requestId": transfer, "recovered": true}])
        )
    );
}

#[tokio::test]
async fn a_payout_is_told_with_the_fee_its_obligation_keeps() {
    let money = Money::start().await;
    let merchant = paid_to(&money).await;
    let body = json!({
        "paymentId": "71", "debitRequestId": ID, "merchantId": merchant, "amount": SENT,
        "fee": FEE,
    });
    done(&money, CALLER, "/ledger/payouts", &body).await;

    let mut with_the_fee = kept(&merchant, 0, false, false, json!([]));
    with_the_fee["fee"] = json!(FEE);
    assert_eq!(payout(&money).await, with_the_fee);
}

#[tokio::test]
async fn a_payout_the_debt_of_the_merchant_takes_whole_is_told_with_nothing_sent() {
    let money = Money::start().await;
    let merchant = paid_to(&money).await;
    posted(
        &money,
        "payout:71",
        &[
            ("MERCHANT_PAYABLES", &merchant, SENT),
            ("MERCHANT_RECEIVABLES", &merchant, -SENT),
        ],
    )
    .await;

    assert_eq!(
        payout(&money).await,
        kept(&merchant, SENT, false, false, json!([]))
    );
}

#[tokio::test]
async fn a_payout_whose_entries_do_not_belong_together_disagrees_and_names_the_first() {
    let money = Money::start().await;
    let merchant = paid_to(&money).await;
    let confirmation = |amount: i64| {
        [
            ("BANK_TRANSFER_CLEARING", "payout:71", amount),
            ("BANK", "", -amount),
        ]
    };
    posted(&money, "confirmed:payout:71", &confirmation(SENT - 1)).await;
    payout_disagrees(&money, "NO_PAYOUT", "confirmed:payout:71").await;

    payout_recorded(&money, &merchant).await;
    let shown = payout_disagrees(&money, "ENTRY_OF_OTHER_LINES", "confirmed:payout:71").await;
    assert_eq!(shown["lineCount"], 2, "{shown}");
    assert_eq!(shown["lines"][0]["amount"], SENT - 1, "{shown}");
}

#[tokio::test]
async fn a_return_or_a_second_payment_without_the_confirmation_disagrees() {
    let money = Money::start().await;
    let merchant = paid_to(&money).await;
    payout_recorded(&money, &merchant).await;
    returned(&money, SENT).await;

    payout_disagrees(&money, "NO_CONFIRMATION", "returned:payout:71").await;
}

#[tokio::test]
async fn a_second_payment_that_lost_its_entry_disagrees_and_a_claim_of_a_remittance_is_not_shown() {
    let money = Money::start().await;
    let merchant = paid_to(&money).await;
    payout_recorded(&money, &merchant).await;
    payout_confirmed(&money).await;
    let transfer = format!("payout-{}", new_request_id());
    owner_runs(
        &money,
        "INSERT INTO bank_claim (debit_request_id, refund_request_id, membership_id, amount, status) \
         VALUES ($1, 'remittance-7-refund', '7', 291, 'OPEN')",
        "remittance-7-decrease",
    )
    .await;
    assert_eq!(
        payout(&money).await,
        kept(&merchant, 0, true, false, json!([]))
    );

    owner_runs(
        &money,
        "INSERT INTO bank_claim (debit_request_id, kind, payment_id, merchant_id, amount, status) \
         VALUES ($1, 'PAYOUT_PAID_TWICE', '71', '9', 291, 'RECOVERABLE')",
        &transfer,
    )
    .await;
    let shown = payout_disagrees(
        &money,
        "NO_ENTRY",
        &format!("confirmed:payout:71:again:{transfer}"),
    )
    .await;
    assert_eq!(shown, Value::Null);
}
