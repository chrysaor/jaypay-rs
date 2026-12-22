mod support;

use std::collections::BTreeSet;

use money_service::application::{TopUpCommand, TopUpStep, carry_top_up};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member, new_request_id};

const CALLER: &str = "wallet-service";
const AMOUNT: i64 = 3_000;
const RECORDS: &str = "/ledger/top-up-records";

async fn posted(
    money: &Money,
    header: (&str, &str),
    path: &str,
    body: &Value,
) -> (StatusCode, Value) {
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

async fn step(money: &Money, id: &str, member: &str, step: &str, held: Option<&str>) {
    let mut body = json!({"membershipId": member, "amount": AMOUNT});
    if let Some(held) = held {
        body["held"] = json!(held);
    }
    let path = format!("/ledger/top-ups/{id}/{step}");
    let (status, answer) = posted(money, ("x-jaypay-service", CALLER), &path, &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

async fn credited(money: &Money) -> String {
    let id = new_request_id();
    step(money, &id, &new_member(), "credit", None).await;
    id
}

async fn credited_by_money_service(money: &Money) -> String {
    let id = new_request_id();
    let mut transaction = money.database.begin().await.unwrap();
    carry_top_up(
        &mut *transaction,
        &TopUpCommand::new(TopUpStep::Credit, &id, &new_member(), AMOUNT),
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    id
}

async fn records(money: &Money, ids: &[&str]) -> Vec<Value> {
    let (status, answer) = posted(
        money,
        ("x-jaypay-service", CALLER),
        RECORDS,
        &json!({"requestIds": ids}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer["topUps"].as_array().unwrap().clone()
}

async fn record(money: &Money, id: &str) -> (String, BTreeSet<String>) {
    let found = records(money, &[id]).await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["requestId"], id);
    (
        found[0]["records"].as_str().unwrap().to_owned(),
        found[0]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["entryKey"].as_str().unwrap().to_owned())
            .collect(),
    )
}

fn kept(records: &str, keys: &[&str]) -> (String, BTreeSet<String>) {
    (
        records.to_owned(),
        keys.iter().map(|key| (*key).to_owned()).collect(),
    )
}

async fn page(money: &Money, query: &str) -> (StatusCode, Value) {
    money
        .send(
            money
                .client()
                .get(format!("{}/ledger/top-up-entries{query}", money.service))
                .header("x-jaypay-service", CALLER),
        )
        .await
}

async fn walked(money: &Money, size: usize) -> (BTreeSet<(String, String)>, u64) {
    let (mut found, mut of_another_flow) = (BTreeSet::new(), 0);
    let mut query = format!("?size={size}");
    loop {
        let (status, answer) = page(money, &query).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        for entry in answer["entries"].as_array().unwrap() {
            let text = |field: &str| entry[field].as_str().unwrap().to_owned();
            assert!(found.insert((text("requestId"), text("entryKey"))));
        }
        of_another_flow += answer["ofAnotherFlow"].as_u64().unwrap();
        match answer["next"].as_str() {
            Some(next) => query = format!("?size={size}&after={next}"),
            None => return (found, of_another_flow),
        }
    }
}

fn found(pairs: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    pairs
        .iter()
        .map(|(id, key)| ((*id).to_owned(), (*key).to_owned()))
        .collect()
}

async fn owner_runs(money: &Money, sql: &'static str, bound: &str) {
    let changed = sqlx::query(sql)
        .bind(bound)
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert!(changed.rows_affected() > 0, "{sql}");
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
async fn the_records_of_a_top_up_carry_each_entry_the_ledger_posted_for_it() {
    let money = Money::start().await;
    let direct = credited(&money).await;
    let (refunded, member) = (new_request_id(), new_member());
    let (hold, release) = (format!("held:{refunded}"), format!("released:{refunded}"));
    let unconfirmed = Some("REFUND_UNCONFIRMED");

    step(&money, &refunded, &member, "void", None).await;
    assert_eq!(record(&money, &refunded).await, kept("AGREES", &[]));
    step(&money, &refunded, &member, "hold", unconfirmed).await;
    assert_eq!(record(&money, &refunded).await, kept("AGREES", &[&hold]));
    step(&money, &refunded, &member, "release", unconfirmed).await;
    assert_eq!(
        record(&money, &refunded).await,
        kept("AGREES", &[&hold, &release])
    );

    let (reviewed, refused) = (new_request_id(), Some("REFUSED_CHARGE"));
    step(&money, &reviewed, &member, "hold", refused).await;
    step(&money, &reviewed, &member, "credit", refused).await;
    let unknown = new_request_id();
    let answers = records(&money, &[&unknown, &direct, &reviewed]).await;
    let of = |id: &str| {
        answers
            .iter()
            .find(|top_up| top_up["requestId"] == id)
            .unwrap()
    };
    assert_eq!(answers.len(), 3);
    assert_eq!(of(&unknown)["records"], "NOTHING");
    assert_eq!(of(&reviewed)["records"], "AGREES");
    assert_eq!(of(&reviewed)["entries"].as_array().unwrap().len(), 3);
    let credit = &of(&direct)["entries"][0];
    assert_eq!(credit["requestId"], direct.as_str());
    assert_eq!(credit["lines"][0]["accountType"], "BANK");
    assert_eq!(credit["lines"][0]["amount"], AMOUNT);
    assert_eq!(credit["lines"][1]["accountType"], "WALLET");
    assert_eq!(credit["lines"][1]["currency"], "KRW");
}

#[tokio::test]
async fn records_that_disagree_are_told_for_that_top_up_alone() {
    let money = Money::start().await;
    let (id, other) = (credited(&money).await, credited(&money).await);
    for (breaks, mends) in [
        (
            "UPDATE ledger_command SET entry_keys = '{}' WHERE business_id = $1",
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id] WHERE business_id = $1",
        ),
        (
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id, business_id] WHERE business_id = $1",
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id] WHERE business_id = $1",
        ),
        (
            "UPDATE ledger_command SET entry_keys = ARRAY[NULL]::text[] WHERE business_id = $1",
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
            "UPDATE wallet_change SET amount = -9223372036854775808 WHERE request_id = $1",
            "UPDATE wallet_change SET amount = 3000 WHERE request_id = $1",
        ),
        (
            "UPDATE wallet_change SET refunded_request_id = 'another' WHERE request_id = $1",
            "UPDATE wallet_change SET refunded_request_id = NULL WHERE request_id = $1",
        ),
        (
            "UPDATE ledger_top_up_opened SET opened_by = 'another' WHERE request_id = $1",
            "UPDATE ledger_top_up_opened SET opened_by = 'wallet-service' WHERE request_id = $1",
        ),
        (
            "DELETE FROM ledger_top_up_opened WHERE request_id = $1",
            "INSERT INTO ledger_top_up_opened (request_id, opened_by) VALUES ($1, 'wallet-service')",
        ),
        (
            "INSERT INTO outlast_saga (kind, id, state, version) VALUES ('recharge', $1, '{}', 1)",
            "DELETE FROM outlast_saga WHERE id = $1",
        ),
    ] {
        owner_runs(&money, breaks, &id).await;
        let shown: &[&str] = if breaks.contains("ledger_top_up_opened") {
            &[]
        } else {
            &[&id]
        };
        assert_eq!(
            record(&money, &id).await,
            kept("DISAGREES", shown),
            "{breaks}"
        );
        assert_eq!(record(&money, &other).await, kept("AGREES", &[&other]));
        owner_runs(&money, mends, &id).await;
        assert_eq!(record(&money, &id).await, kept("AGREES", &[&id]), "{mends}");
    }
    owner_runs(
        &money,
        "DELETE FROM ledger_command WHERE business_id = $1",
        &id,
    )
    .await;
    assert_eq!(record(&money, &id).await, kept("DISAGREES", &[&id]));
}

#[tokio::test]
async fn a_result_that_its_entries_do_not_carry_disagrees() {
    let money = Money::start().await;
    let (id, member) = (new_request_id(), new_member());
    let results = async |allowed: &[&str]| {
        for result in [
            "FAILED",
            "SUCCEEDED",
            "ROLLBACK_UNCONFIRMED",
            "CHARGE_REFUSED_BUT_MOVED",
            "PENDING",
            allowed[0],
        ] {
            for sql in [
                "UPDATE wallet_change SET status = $2 WHERE request_id = $1",
                "UPDATE ledger_command SET result = $2 WHERE business_id = $1",
            ] {
                sqlx::query(sql)
                    .bind(&id)
                    .bind(result)
                    .execute(money.owner.pool())
                    .await
                    .unwrap();
            }
            let expected = if allowed.contains(&result) {
                "AGREES"
            } else {
                "DISAGREES"
            };
            assert_eq!(
                record(&money, &id).await.0,
                expected,
                "{result} of {allowed:?}"
            );
        }
    };
    let held = Some("REFUND_UNCONFIRMED");
    step(&money, &id, &member, "void", None).await;
    results(&["FAILED"]).await;
    step(&money, &id, &member, "hold", held).await;
    results(&["ROLLBACK_UNCONFIRMED", "CHARGE_REFUSED_BUT_MOVED"]).await;
    step(&money, &id, &member, "release", held).await;
    results(&["FAILED"]).await;
}

#[tokio::test]
async fn the_walk_finds_an_entry_of_no_flow_and_counts_one_of_another() {
    let money = Money::start().await;
    let ours = credited(&money).await;
    let old = credited_by_money_service(&money).await;
    let (status, adjusted) = posted(
        &money,
        ("x-jaypay-staff", "operator-kim"),
        "/ledger/adjustment-requests",
        &json!({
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
    assert_eq!(status, StatusCode::CREATED, "{adjusted}");
    let adjustment = adjusted["entryKey"].as_str().unwrap();
    journal(&money, "opening:7", ("BANK", ""), ("WALLET", "7")).await;
    journal(&money, "payout:1", ("MERCHANT_PAYABLES", "9"), ("BANK", "")).await;

    for size in [1, 2, 1000] {
        assert_eq!(walked(&money, size).await, (found(&[(&ours, &ours)]), 3));
    }

    owner_runs(
        &money,
        "UPDATE ledger_command SET entry_keys = ARRAY['other'] WHERE scope = 'ADJUSTMENT' AND business_id = $1",
        adjustment,
    )
    .await;
    owner_runs(
        &money,
        "DELETE FROM wallet_change WHERE request_id = $1",
        &old,
    )
    .await;
    journal(&money, "opening:8", ("BANK", ""), ("WALLET", "9")).await;
    let orphan = new_request_id();
    let orphan_hold = format!("held:{orphan}");
    journal(
        &money,
        &orphan_hold,
        ("BANK", ""),
        ("RECHARGE_SUSPENSE", &orphan),
    )
    .await;

    assert_eq!(
        walked(&money, 2).await,
        (
            found(&[
                (&ours, &ours),
                (&old, &old),
                (adjustment, adjustment),
                ("opening:8", "opening:8"),
                (&orphan, &orphan_hold),
            ]),
            1
        )
    );
    assert_eq!(
        record(&money, &orphan).await,
        kept("DISAGREES", &[&orphan_hold])
    );
}

#[tokio::test]
async fn an_id_of_another_flow_disagrees_and_shows_none_of_its_entries() {
    let money = Money::start().await;
    let old = credited_by_money_service(&money).await;
    let payment = new_request_id();
    journal(
        &money,
        &payment,
        ("WALLET", "7"),
        ("MERCHANT_PAYABLES", "9"),
    )
    .await;

    let of_another = credited(&money).await;
    owner_runs(
        &money,
        "UPDATE ledger_top_up_opened SET opened_by = 'another' WHERE request_id = $1",
        &of_another,
    )
    .await;

    for id in [&old, &payment, &of_another] {
        assert_eq!(record(&money, id).await, kept("DISAGREES", &[]));
    }
    assert_eq!(walked(&money, 10).await, (found(&[]), 2));
}

#[tokio::test]
async fn a_hold_of_the_release_before_belongs_to_the_owner_of_its_suspense_account() {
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

    assert_eq!(record(&money, &named_like_it).await, kept("AGREES", &[]));
    assert_eq!(
        record(&money, &old).await,
        kept("DISAGREES", &[&named_like_it])
    );
    assert_eq!(
        walked(&money, 10).await,
        (found(&[(&old, &named_like_it)]), 0)
    );
}

#[tokio::test]
async fn only_the_service_of_the_top_ups_may_ask_and_only_for_a_bounded_number() {
    let money = Money::start().await;
    let ids = |count: usize| (0..count).map(|_| new_request_id()).collect::<Vec<_>>();
    let one = json!({"requestIds": ids(1)});
    for caller in ["payment-service", "money-service"] {
        let (status, refused) = posted(&money, ("x-jaypay-service", caller), RECORDS, &one).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    }
    let (status, refused) = money.get("/ledger/top-up-entries").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    let twice = new_request_id();
    for wrong in [
        json!({}),
        json!({"requestIds": null}),
        json!({"requestIds": "r-1"}),
        json!({"requestIds": []}),
        json!({"requestIds": [twice, twice]}),
        json!({"requestIds": ["held:r-1"]}),
        json!({"requestIds": ids(201)}),
    ] {
        let (status, refused) = posted(&money, ("x-jaypay-service", CALLER), RECORDS, &wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(refused["error"], "INVALID_REQUEST_IDS", "{wrong}");
    }
    let (status, most) = posted(
        &money,
        ("x-jaypay-service", CALLER),
        RECORDS,
        &json!({"requestIds": ids(200)}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{most}");
    assert_eq!(most["topUps"].as_array().unwrap().len(), 200);
    assert!(most["readAt"].is_string() && most["watermark"].is_string());
    let too_long = format!("?after={}", "61".repeat(256));
    for query in [
        "?size=0",
        "?size=1001",
        "?after=xyz",
        "?after=00",
        &too_long,
        "?requestId=r-1",
    ] {
        let (status, refused) = page(&money, query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(refused["error"], "INVALID_PAGE", "{query}");
    }
}
