mod support;

use money_service::adapter::debit_snapshot::{begin, capture};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::Row;
use support::{Money, change_body, new_member, new_request_id, payment_body, refund_body};

const CALLER: &str = "payment-service";

struct Recorded {
    caller: Option<String>,
    operation: String,
    fingerprint: String,
    fingerprint_version: i16,
    result: String,
    entry_keys: Vec<String>,
}

async fn recorded(money: &Money, business_id: &str) -> Vec<Recorded> {
    sqlx::query(
        "SELECT caller, operation, fingerprint, fingerprint_version, result, entry_keys \
         FROM ledger_command WHERE business_id = $1 ORDER BY operation",
    )
    .bind(business_id)
    .fetch_all(money.database.pool())
    .await
    .unwrap()
    .into_iter()
    .map(|row| Recorded {
        caller: row.get("caller"),
        operation: row.get("operation"),
        fingerprint: row.get("fingerprint"),
        fingerprint_version: row.get("fingerprint_version"),
        result: row.get("result"),
        entry_keys: row.get("entry_keys"),
    })
    .collect()
}

async fn sent(money: &Money, path: &str, body: &str) -> (StatusCode, Value) {
    money
        .send(
            money
                .client()
                .post(format!("{}{path}", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-service", CALLER)
                .body(body.to_owned()),
        )
        .await
}

fn bank_transfer_body(request_id: &str, member: &str, amount: i64) -> String {
    json!({
        "requestId": request_id,
        "targetMembershipId": member,
        "amount": amount,
        "bankTransfer": true
    })
    .to_string()
}

struct Sent {
    path: &'static str,
    request_id: String,
    body: String,
    other_payload: String,
    operation: &'static str,
    result: &'static str,
    entries: usize,
}

async fn the_commands_of_a_wallet(money: &Money) -> Vec<Sent> {
    let member = money.member_with_balance(5000).await;
    let merchant = new_member();
    let other_merchant = new_member();
    let refunded = new_request_id();
    money
        .applied("/money/decrease", &refunded, &member, 200)
        .await;
    let other_refunded = new_request_id();
    money
        .applied("/money/decrease", &other_refunded, &member, 200)
        .await;
    let ids: Vec<String> = (0..7).map(|_| new_request_id()).collect();
    vec![
        Sent {
            path: "/money/increase",
            request_id: ids[0].clone(),
            body: change_body(&ids[0], &member, "300"),
            other_payload: change_body(&ids[0], &member, "301"),
            operation: "CREDIT",
            result: "SUCCEEDED",
            entries: 1,
        },
        Sent {
            path: "/money/decrease",
            request_id: ids[1].clone(),
            body: change_body(&ids[1], &member, "300"),
            other_payload: bank_transfer_body(&ids[1], &member, 300),
            operation: "DEBIT_TO_BANK",
            result: "SUCCEEDED",
            entries: 1,
        },
        Sent {
            path: "/money/decrease",
            request_id: ids[2].clone(),
            body: bank_transfer_body(&ids[2], &member, 300),
            other_payload: change_body(&ids[2], &member, "300"),
            operation: "TRANSFER_TO_BANK",
            result: "SUCCEEDED",
            entries: 1,
        },
        Sent {
            path: "/money/decrease",
            request_id: ids[3].clone(),
            body: payment_body(&ids[3], &member, &merchant, 300, "9"),
            other_payload: payment_body(&ids[3], &member, &other_merchant, 300, "9"),
            operation: "PAYMENT",
            result: "SUCCEEDED",
            entries: 1,
        },
        Sent {
            path: "/money/decrease",
            request_id: ids[4].clone(),
            body: payment_body(&ids[4], &member, &merchant, 300, "9"),
            other_payload: payment_body(&ids[4], &member, &merchant, 300, "10"),
            operation: "PAYMENT",
            result: "SUCCEEDED",
            entries: 1,
        },
        Sent {
            path: "/money/increase/void",
            request_id: ids[5].clone(),
            body: change_body(&ids[5], &member, "300"),
            other_payload: change_body(&ids[5], &member, "301"),
            operation: "REVERSAL",
            result: "VOIDED",
            entries: 0,
        },
        Sent {
            path: "/money/refund",
            request_id: ids[6].clone(),
            body: refund_body(&ids[6], &refunded),
            other_payload: refund_body(&ids[6], &other_refunded),
            operation: "REFUND",
            result: "SUCCEEDED",
            entries: 1,
        },
    ]
}

#[tokio::test]
async fn a_command_leaves_one_record_and_the_same_command_again_answers_what_it_answered() {
    let money = Money::start().await;

    for command in the_commands_of_a_wallet(&money).await {
        let (status, first) = sent(&money, command.path, &command.body).await;
        assert_eq!(status, StatusCode::OK, "{} {first}", command.operation);
        let (status, again) = sent(&money, command.path, &command.body).await;
        assert_eq!(status, StatusCode::OK, "{} {again}", command.operation);
        assert_eq!(first, again, "{}", command.operation);

        let records = recorded(&money, &command.request_id).await;
        assert_eq!(records.len(), 1, "{}", command.operation);
        let record = &records[0];
        assert_eq!(record.caller.as_deref(), Some(CALLER));
        assert_eq!(record.operation, command.operation);
        assert_eq!(record.result, command.result, "{}", command.operation);
        assert_eq!(record.fingerprint_version, 1);
        assert_eq!(record.fingerprint.len(), 64, "{}", command.operation);
        assert_eq!(
            record.entry_keys.len(),
            command.entries,
            "{}",
            command.operation
        );
        let entries: i64 =
            sqlx::query_scalar("SELECT count(*) FROM ledger_entry WHERE entry_key = ANY($1)")
                .bind(&record.entry_keys)
                .fetch_one(money.database.pool())
                .await
                .unwrap();
        assert_eq!(entries, command.entries as i64, "{}", command.operation);
    }
}

#[tokio::test]
async fn a_command_with_another_payload_under_its_identity_is_refused() {
    let money = Money::start().await;

    for command in the_commands_of_a_wallet(&money).await {
        let (status, first) = sent(&money, command.path, &command.body).await;
        assert_eq!(status, StatusCode::OK, "{} {first}", command.operation);
        let before = recorded(&money, &command.request_id).await;

        let (status, refused) = sent(&money, command.path, &command.other_payload).await;

        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "{} {refused}",
            command.operation
        );
        let after = recorded(&money, &command.request_id).await;
        assert_eq!(after.len(), 1, "{}", command.operation);
        assert_eq!(after[0].fingerprint, before[0].fingerprint);
        assert_eq!(after[0].result, before[0].result);
        let (status, again) = sent(&money, command.path, &command.body).await;
        assert_eq!(status, StatusCode::OK, "{} {again}", command.operation);
        assert_eq!(first, again, "{}", command.operation);
    }
}

#[tokio::test]
async fn a_refused_change_is_recorded_with_its_refusal_and_no_entry() {
    let money = Money::start().await;
    let member = money.member_with_balance(100).await;
    let request_id = new_request_id();
    let body = change_body(&request_id, &member, "300");

    let (status, first) = sent(&money, "/money/decrease", &body).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let (_, again) = sent(&money, "/money/decrease", &body).await;

    assert_eq!(first, again);
    let records = recorded(&money, &request_id).await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].operation, "DEBIT_TO_BANK");
    assert_eq!(records[0].result, "FAILED");
    assert!(records[0].entry_keys.is_empty());
}

#[tokio::test]
async fn a_command_without_a_named_caller_is_recorded_without_one() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let request_id = new_request_id();

    money
        .applied("/money/increase", &request_id, &member, 300)
        .await;

    let records = recorded(&money, &request_id).await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].caller, None);
}

#[tokio::test]
async fn a_request_id_recorded_before_the_command_record_answers_what_it_answered_then() {
    let money = Money::start().await;
    let mut answered = Vec::new();
    for command in the_commands_of_a_wallet(&money).await {
        let (status, first) = sent(&money, command.path, &command.body).await;
        assert_eq!(status, StatusCode::OK, "{} {first}", command.operation);
        answered.push((command, first));
    }
    sqlx::query("DELETE FROM ledger_command")
        .execute(money.owner.pool())
        .await
        .unwrap();

    for (command, first) in answered {
        let (status, again) = sent(&money, command.path, &command.body).await;

        assert_eq!(status, StatusCode::OK, "{} {again}", command.operation);
        assert_eq!(first, again, "{}", command.operation);
        let records = recorded(&money, &command.request_id).await;
        if command.operation == "REVERSAL" {
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].result, command.result);
        } else {
            assert!(records.is_empty(), "{}", command.operation);
        }
    }
}

#[tokio::test]
async fn a_request_id_recorded_before_the_command_record_is_refused_with_another_amount() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    for path in [
        "/money/increase",
        "/money/decrease",
        "/money/increase/void",
        "/money/decrease/void",
    ] {
        let request_id = new_request_id();
        let (status, _) = sent(&money, path, &change_body(&request_id, &member, "300")).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        sqlx::query("DELETE FROM ledger_command WHERE business_id = $1")
            .bind(&request_id)
            .execute(money.owner.pool())
            .await
            .unwrap();

        let (status, refused) = sent(&money, path, &change_body(&request_id, &member, "301")).await;

        assert_eq!(status, StatusCode::CONFLICT, "{path} {refused}");
    }
}

#[tokio::test]
async fn a_payment_of_a_member_without_a_wallet_is_refused_the_same_way_again() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = new_request_id();
    let body = payment_body(&request_id, &member, &new_member(), 1, "0");

    let first = money.post_json("/money/decrease", &body).await;
    let again = money.post_json("/money/decrease", &body).await;

    assert_eq!(first.0, StatusCode::OK, "{}", first.1);
    assert_eq!(first, again);
    let records = recorded(&money, &request_id).await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].result, "FAILED");
}

#[tokio::test]
async fn debit_snapshot_refuses_a_payment_without_its_command() {
    let money = Money::start().await;
    let payer = money.member_with_balance(5000).await;
    let key = "payment-1-decrease";
    let body = payment_body(key, &payer, &new_member(), 300, "9");
    assert_eq!(
        sent(&money, "/money/decrease", &body).await.0,
        StatusCode::OK
    );
    assert_eq!(
        capture(&money.database, 1, 1).await.unwrap().debits.len(),
        1
    );
    for (generation, statement) in [
        (
            2,
            "UPDATE ledger_command SET entry_keys = ARRAY['other'] WHERE scope = 'CHANGE' AND business_id = $1",
        ),
        (
            3,
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id], fingerprint = 'wrong' WHERE scope = 'CHANGE' AND business_id = $1",
        ),
        (
            4,
            "DELETE FROM ledger_command WHERE scope = 'CHANGE' AND business_id = $1",
        ),
        (
            5,
            "DELETE FROM outlast_event WHERE stream_kind = 'wallet' AND event_type = 'wallet-paid' AND payload->>'requestId' = $1",
        ),
    ] {
        let changed = sqlx::query(statement)
            .bind(key)
            .execute(money.owner.pool())
            .await
            .unwrap();
        assert_eq!(changed.rows_affected(), 1);
        assert!(capture(&money.database, generation, 1).await.is_err());
    }
}

#[tokio::test]
async fn debit_snapshot_keeps_the_merchant_and_signed_lines_even_for_a_full_fee() {
    let money = Money::start().await;
    let payer = money.member_with_balance(5000).await;
    let merchant = new_member();
    let key = "payment-1-decrease";
    let other = new_request_id();
    let db = &money.database;
    assert!(capture(db, 0, 1).await.is_err());
    assert!(capture(db, 1, 0).await.is_err());
    assert!(capture(db, 2, 1).await.unwrap().debits.is_empty());
    let body = payment_body(key, &payer, &merchant, 300, "300");
    for _ in 0..2 {
        assert_eq!(
            sent(&money, "/money/decrease", &body).await.0,
            StatusCode::OK
        );
    }
    let before = capture(db, 3, 1).await.unwrap();
    assert_eq!(before.generation, 3);
    assert_ne!(before.watermark, 0);
    assert_eq!(before.debits.len(), 1);
    let body = payment_body(&other, &payer, &merchant, 300, "0");
    assert_eq!(
        sent(&money, "/money/decrease", &body).await.0,
        StatusCode::OK
    );
    assert!(capture(db, 4, 1).await.is_err());
    for generation in [5, 6] {
        let read = capture(db, generation, 2).await.unwrap();
        assert_eq!(read.debits.len(), 2);
        for (id, account, owner) in [
            (key, "FEE_REVENUE", ""),
            (other.as_str(), "MERCHANT_PAYABLES", merchant.as_str()),
        ] {
            let debit = read.debits.iter().find(|item| item.key == id).unwrap();
            assert_eq!(debit.merchant, merchant);
            assert_eq!(debit.lines.len(), 2);
            for (kind, holder, amount) in [("WALLET", payer.as_str(), 300), (account, owner, -300)]
            {
                assert!(debit.lines.iter().any(|line| {
                    line.account_type == kind
                        && line.account_owner == holder
                        && line.amount == amount
                        && line.currency == "KRW"
                }));
            }
        }
    }
    assert_eq!(money.balance_of(&payer).await, 4400);
}

#[tokio::test]
async fn debit_snapshot_skips_refusals_voids_and_unrelated_movements() {
    let money = Money::start().await;
    let payer = money.member_with_balance(100).await;
    let failed = "payment-1-decrease";
    let body = payment_body(failed, &payer, &new_member(), 300, "9");
    assert_eq!(
        sent(&money, "/money/decrease", &body).await.0,
        StatusCode::OK
    );
    assert_eq!(recorded(&money, failed).await[0].result, "FAILED");
    let body = change_body("payment-2-decrease", &payer, "300");
    assert_eq!(
        sent(&money, "/money/decrease/void", &body).await.0,
        StatusCode::OK
    );
    money
        .applied("/money/decrease", &new_request_id(), &payer, 50)
        .await;
    let read = capture(&money.database, 1, 10).await.unwrap();
    assert!(read.debits.is_empty());
    assert!(read.controls.digests.is_empty());
    assert_eq!((read.controls.gross, read.controls.net), (0, 0));
}

#[tokio::test]
async fn debit_snapshot_distinguishes_a_captured_hold_from_a_payment_with_the_same_lines() {
    let money = Money::start().await;
    let payer = money.member_with_balance(1000).await;
    let merchant = new_member();
    let key = new_request_id();
    let hold = json!({
        "holdKey": key,
        "accountType": "WALLET",
        "accountOwner": payer,
        "amount": 300,
        "expiresInSeconds": 600,
        "counterLines": [
            {"accountType":"MERCHANT_PAYABLES","accountOwner":merchant,"amount":270},
            {"accountType":"FEE_REVENUE","amount":30}
        ]
    });
    let (status, answer) = sent(&money, "/ledger/holds", &hold.to_string()).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, answer) = sent(&money, &format!("/ledger/holds/{key}/capture"), "").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let debit = "payment-3-decrease";
    let body = payment_body(debit, &payer, &merchant, 300, "30");
    assert_eq!(
        sent(&money, "/money/decrease", &body).await.0,
        StatusCode::OK
    );
    assert_eq!(money.balance_of(&payer).await, 400);
    let read = capture(&money.database, 1, 1).await.unwrap();
    assert_eq!(read.debits.len(), 1);
    assert_eq!(read.debits[0].key, debit);
}

#[tokio::test]
async fn debit_snapshot_keeps_the_inventory_when_another_payment_arrives_between_reads() {
    let money = Money::start().await;
    let payer = money.member_with_balance(5000).await;
    let merchant = new_member();
    let db = &money.database;
    for (key, fee) in [("payment-11-decrease", "300"), ("payment-12-decrease", "0")] {
        let body = payment_body(key, &payer, &merchant, 300, fee);
        assert_eq!(
            sent(&money, "/money/decrease", &body).await.0,
            StatusCode::OK
        );
    }
    assert!(begin(db, 1, 3, 0).await.is_err());
    let before = capture(db, 1, 2).await.unwrap();
    let reader = begin(db, 2, 2, 1).await.unwrap();
    let body = payment_body("payment-13-decrease", &payer, &merchant, 300, "9");
    for _ in 0..2 {
        assert_eq!(
            sent(&money, "/money/decrease", &body).await.0,
            StatusCode::OK
        );
    }
    let read = reader.finish().await.unwrap();
    let controls = &read.controls;
    assert_eq!(controls.generation, 2);
    assert_eq!(controls.watermark, read.watermark);
    assert_eq!(controls.cutoff, read.cutoff);
    assert_eq!(controls.digests, before.controls.digests);
    assert_eq!((controls.gross, controls.net), (600, 300));
    let keys = ["payment-11-decrease", "payment-12-decrease"];
    assert_eq!(
        read.debits
            .iter()
            .map(|d| d.key.as_str())
            .collect::<Vec<_>>(),
        keys
    );
    assert_eq!(
        controls
            .digests
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        keys
    );
    assert_ne!(controls.digests[keys[0]], controls.digests[keys[1]]);
    assert!(begin(db, 3, 2, 1).await.is_err());
    drop(begin(db, 4, 3, 1).await.unwrap());
    let fresh = capture(db, 5, 3).await.unwrap();
    assert_eq!(fresh.debits.len(), 3);
    assert_eq!(fresh.controls.digests.len(), 3);
    assert!(fresh.controls.digests.contains_key("payment-13-decrease"));
    assert_eq!((fresh.controls.gross, fresh.controls.net), (900, 591));
    assert_eq!(money.balance_of(&payer).await, 4100);
}

#[tokio::test]
async fn debit_snapshot_refuses_a_page_that_omits_a_verified_payment() {
    let money = Money::start().await;
    let payer = money.member_with_balance(5000).await;
    let key = "payment-1-decrease";
    let body = payment_body(key, &payer, &new_member(), 300, "9");
    assert_eq!(
        sent(&money, "/money/decrease", &body).await.0,
        StatusCode::OK
    );
    sqlx::query("ALTER TABLE outlast_event ALTER COLUMN position SET MINVALUE 0 RESTART WITH 0")
        .execute(money.owner.pool())
        .await
        .unwrap();
    let position: i64 = sqlx::query_scalar(
        "UPDATE outlast_event SET position = DEFAULT WHERE stream_kind = 'wallet' \
         AND event_type = 'wallet-paid' AND payload->>'requestId' = $1 RETURNING position",
    )
    .bind(key)
    .fetch_one(money.owner.pool())
    .await
    .unwrap();
    assert_eq!(position, 0);
    let reader = begin(&money.database, 1, 1, 1).await.unwrap();
    assert!(reader.finish().await.is_err());
    assert_eq!(money.balance_of(&payer).await, 4700);
}
