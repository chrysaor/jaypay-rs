mod support;

use std::collections::BTreeSet;

use money_service::{
    adapter::top_up_entries::{NotTaken, Snapshot, begin},
    application::{TopUpCommand, TopUpStep, carry_top_up},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member, new_request_id};

const CALLER: &str = "wallet-service";
const AMOUNT: i64 = 3_000;

async fn posted(money: &Money, header: (&str, &str), path: &str, body: Value) -> Value {
    let (status, answer) = money
        .send(
            money
                .client()
                .post(format!("{}{path}", money.service))
                .header("content-type", "application/json")
                .header(header.0, header.1)
                .body(body.to_string()),
        )
        .await;
    assert!(
        status == StatusCode::OK || status == StatusCode::CREATED,
        "{answer}"
    );
    answer
}

async fn step(money: &Money, id: &str, member: &str, step: &str, held: Option<&str>) {
    let mut body = json!({"membershipId": member, "amount": AMOUNT});
    if let Some(held) = held {
        body["held"] = json!(held);
    }
    posted(
        money,
        ("x-jaypay-service", CALLER),
        &format!("/ledger/top-ups/{id}/{step}"),
        body,
    )
    .await;
}

async fn credited(money: &Money) -> String {
    let id = new_request_id();
    step(money, &id, &new_member(), "credit", None).await;
    id
}

async fn taken(money: &Money, page_size: u32) -> Snapshot {
    begin(&money.database, CALLER, 1, 100, page_size)
        .await
        .unwrap()
        .finish()
        .await
        .unwrap()
}

async fn refused(money: &Money) -> NotTaken {
    match begin(&money.database, CALLER, 1, 100, 10).await {
        Ok(_) => panic!("the snapshot was taken"),
        Err(refusal) => refusal,
    }
}

async fn owner_runs(money: &Money, sql: &'static str, bound: &str) {
    let changed = sqlx::query(sql)
        .bind(bound)
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert!(changed.rows_affected() > 0, "{sql}");
}

fn keys(snapshot: &Snapshot) -> BTreeSet<(&str, &str)> {
    snapshot
        .entries
        .iter()
        .map(|entry| (entry.request_id.as_str(), entry.key.as_str()))
        .collect()
}

#[tokio::test]
async fn every_entry_of_a_top_up_is_read_under_its_id_as_it_stood_at_the_start() {
    let money = Money::start().await;
    let direct = credited(&money).await;
    let (refunded, member) = (new_request_id(), new_member());
    step(&money, &refunded, &member, "void", None).await;
    step(
        &money,
        &refunded,
        &member,
        "hold",
        Some("REFUND_UNCONFIRMED"),
    )
    .await;
    let voided = new_request_id();
    step(&money, &voided, &new_member(), "void", None).await;

    let reader = begin(&money.database, CALLER, 1, 100, 1).await.unwrap();
    step(
        &money,
        &refunded,
        &member,
        "release",
        Some("REFUND_UNCONFIRMED"),
    )
    .await;
    credited(&money).await;
    let before = reader.finish().await.unwrap();

    let hold = format!("held:{refunded}");
    let release = format!("released:{refunded}");
    assert_eq!(
        keys(&before),
        BTreeSet::from([(direct.as_str(), direct.as_str()), (&refunded, &hold)])
    );
    assert_eq!(
        (before.controls.credited, before.controls.held),
        (i128::from(AMOUNT), i128::from(AMOUNT))
    );

    let after = taken(&money, 2).await;
    assert!(keys(&after).contains(&(refunded.as_str(), release.as_str())));
    assert_eq!(after.entries.len(), 4);
    assert_eq!(
        (after.controls.credited, after.controls.held),
        (i128::from(2 * AMOUNT), 0)
    );
    assert_eq!(after.left_out, 0);
}

#[tokio::test]
async fn an_entry_of_another_flow_is_counted_and_one_of_no_flow_is_read() {
    let money = Money::start().await;
    let ours = credited(&money).await;
    let old = new_request_id();
    let mut transaction = money.database.begin().await.unwrap();
    carry_top_up(
        &mut *transaction,
        &TopUpCommand::new(TopUpStep::Credit, &old, &new_member(), AMOUNT),
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    let adjusted = posted(
        &money,
        ("x-jaypay-staff", "operator-kim"),
        "/ledger/adjustment-requests",
        json!({
            "requestId": new_request_id(),
            "lines": [
                {"accountType": "BANK", "accountOwner": "", "amount": 100},
                {"accountType": "WALLET", "accountOwner": new_member(), "amount": -100},
            ],
            "incident": "INC-8",
            "reasonCode": "SYSTEM_FAULT",
            "reason": "The credit was missing",
            "reference": "ticket 8",
        }),
    )
    .await;
    let adjustment = adjusted["entryKey"].as_str().unwrap();

    let read = taken(&money, 10).await;
    assert_eq!(
        keys(&read),
        BTreeSet::from([(ours.as_str(), ours.as_str())])
    );
    assert_eq!(read.left_out, 2);

    owner_runs(
        &money,
        "UPDATE ledger_command SET entry_keys = ARRAY['other'] WHERE scope = 'ADJUSTMENT' AND business_id = $1",
        adjustment,
    )
    .await;
    owner_runs(
        &money,
        "DELETE FROM ledger_command WHERE scope = 'CHANGE' AND business_id = $1",
        &old,
    )
    .await;
    owner_runs(
        &money,
        "DELETE FROM wallet_change WHERE request_id = $1",
        &old,
    )
    .await;

    let read = taken(&money, 10).await;
    assert_eq!(
        keys(&read),
        BTreeSet::from([
            (ours.as_str(), ours.as_str()),
            (&old, &old),
            (adjustment, adjustment),
        ])
    );
    assert_eq!(read.left_out, 0);
}

#[tokio::test]
async fn records_of_a_top_up_that_disagree_refuse_the_snapshot_and_name_it() {
    let money = Money::start().await;
    let id = credited(&money).await;
    for (breaks, mends) in [
        (
            "UPDATE ledger_command SET entry_keys = '{}' WHERE business_id = $1",
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id] WHERE business_id = $1",
        ),
        (
            "UPDATE ledger_command SET result = 'FAILED' WHERE business_id = $1",
            "UPDATE ledger_command SET result = 'SUCCEEDED' WHERE business_id = $1",
        ),
        (
            "UPDATE ledger_command SET operation = 'CREDIT' WHERE business_id = $1",
            "UPDATE ledger_command SET operation = 'TOP_UP' WHERE business_id = $1",
        ),
        (
            "UPDATE wallet_change SET amount = amount + 1 WHERE request_id = $1",
            "UPDATE wallet_change SET amount = amount - 1 WHERE request_id = $1",
        ),
        (
            "UPDATE ledger_top_up_opened SET opened_by = 'another' WHERE request_id = $1",
            "UPDATE ledger_top_up_opened SET opened_by = 'wallet-service' WHERE request_id = $1",
        ),
        (
            "UPDATE wallet_change SET amount = -9223372036854775808 WHERE request_id = $1",
            "UPDATE wallet_change SET amount = 3000 WHERE request_id = $1",
        ),
        (
            "UPDATE wallet_change SET refunded_request_id = 'another' WHERE request_id = $1",
            "UPDATE wallet_change SET refunded_request_id = NULL WHERE request_id = $1",
        ),
        (
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id, business_id] WHERE business_id = $1",
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id] WHERE business_id = $1",
        ),
        (
            "INSERT INTO outlast_saga (kind, id, state, version) VALUES ('recharge', $1, '{}', 1)",
            "DELETE FROM outlast_saga WHERE id = $1",
        ),
    ] {
        owner_runs(&money, breaks, &id).await;
        let refusal = begin(&money.database, CALLER, 1, 100, 10).await.err();
        assert_eq!(refusal, Some(NotTaken::TopUp(id.clone())), "{breaks}");
        owner_runs(&money, mends, &id).await;
        assert_eq!(taken(&money, 10).await.entries.len(), 1, "{mends}");
    }
    owner_runs(
        &money,
        "DELETE FROM ledger_command WHERE business_id = $1",
        &id,
    )
    .await;
    assert_eq!(refused(&money).await, NotTaken::TopUp(id));
}

async fn journal(money: &Money, key: &str, debited: (&str, &str), credited: (&str, &str)) {
    let mut entry = money.owner.pool().begin().await.unwrap();
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
        .bind(key)
        .execute(&mut *entry)
        .await
        .unwrap();
    for ((account, owner), amount) in [(debited, AMOUNT), (credited, -AMOUNT)] {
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
async fn an_opening_balance_is_left_out_only_under_the_key_of_its_wallet() {
    let money = Money::start().await;
    journal(&money, "opening:7", ("BANK", ""), ("WALLET", "7")).await;
    journal(&money, "opening:8", ("BANK", ""), ("WALLET", "9")).await;

    let read = taken(&money, 10).await;

    assert_eq!(keys(&read), BTreeSet::from([("opening:8", "opening:8")]));
    assert_eq!(read.left_out, 1);
}

#[tokio::test]
async fn a_hold_of_the_release_before_is_no_entry_of_the_top_up_its_key_reads_as() {
    let money = Money::start().await;
    let old = new_request_id();
    let named_like_it = format!("{old}-held");
    journal(
        &money,
        &named_like_it,
        ("BANK", ""),
        ("RECHARGE_SUSPENSE", &old),
    )
    .await;
    step(&money, &named_like_it, &new_member(), "void", None).await;

    let read = taken(&money, 10).await;

    assert_eq!(
        keys(&read),
        BTreeSet::from([(old.as_str(), named_like_it.as_str())])
    );
}

#[tokio::test]
async fn a_result_that_its_entries_do_not_carry_refuses_the_snapshot() {
    let money = Money::start().await;
    let (id, member) = (new_request_id(), new_member());
    step(&money, &id, &member, "void", None).await;
    let results = async |allowed: &[&str]| {
        for result in [
            "FAILED",
            "SUCCEEDED",
            "ROLLBACK_UNCONFIRMED",
            "CHARGE_REFUSED_BUT_MOVED",
            "PENDING",
        ] {
            let mut change = money.owner.pool().begin().await.unwrap();
            for sql in [
                "UPDATE wallet_change SET status = $2 WHERE request_id = $1",
                "UPDATE ledger_command SET result = $2 WHERE business_id = $1",
            ] {
                sqlx::query(sql)
                    .bind(&id)
                    .bind(result)
                    .execute(&mut *change)
                    .await
                    .unwrap();
            }
            change.commit().await.unwrap();
            let refusal = begin(&money.database, CALLER, 1, 100, 10).await.err();
            let expected = (!allowed.contains(&result)).then(|| NotTaken::TopUp(id.clone()));
            assert_eq!(refusal, expected, "{result} of {allowed:?}");
        }
        for sql in [
            "UPDATE wallet_change SET status = $2 WHERE request_id = $1",
            "UPDATE ledger_command SET result = $2 WHERE business_id = $1",
        ] {
            sqlx::query(sql)
                .bind(&id)
                .bind(allowed[0])
                .execute(money.owner.pool())
                .await
                .unwrap();
        }
    };
    results(&["FAILED"]).await;
    let held = Some("REFUND_UNCONFIRMED");
    step(&money, &id, &member, "hold", held).await;
    results(&["ROLLBACK_UNCONFIRMED", "CHARGE_REFUSED_BUT_MOVED"]).await;
    let reviewed = new_request_id();
    step(&money, &reviewed, &member, "hold", Some("REFUSED_CHARGE")).await;
    step(&money, &reviewed, &member, "credit", Some("REFUSED_CHARGE")).await;
    assert_eq!(taken(&money, 1).await.entries.len(), 4);
    step(&money, &id, &member, "release", held).await;
    results(&["FAILED"]).await;
}

#[tokio::test]
async fn an_empty_ledger_is_a_snapshot_and_bounds_that_are_zero_or_too_low_are_not() {
    let money = Money::start().await;
    for (generation, limit, page_size) in [(0, 1, 1), (1, 0, 1), (1, 1, 0)] {
        assert_eq!(
            begin(&money.database, CALLER, generation, limit, page_size)
                .await
                .err(),
            Some(NotTaken::Bounds)
        );
    }
    let empty = taken(&money, 1).await;
    assert!(empty.entries.is_empty() && empty.controls.digests.is_empty());
    credited(&money).await;
    assert!(begin(&money.database, CALLER, 1, 1, 1).await.is_ok());
    step(&money, &new_request_id(), &new_member(), "void", None).await;
    assert_eq!(
        begin(&money.database, CALLER, 1, 1, 1).await.err(),
        Some(NotTaken::TooMany),
        "a top-up without an entry counts too"
    );
    assert!(begin(&money.database, CALLER, 1, 2, 1).await.is_ok());
    credited(&money).await;
    assert_eq!(
        begin(&money.database, CALLER, 1, 2, 1).await.err(),
        Some(NotTaken::TooMany)
    );
}
