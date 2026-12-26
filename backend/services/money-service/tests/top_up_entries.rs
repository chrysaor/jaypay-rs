mod support;

use std::collections::BTreeSet;

use money_service::adapter::{
    cursor::cursor_of,
    new_top_up_entries::{COUNTED_BETWEEN, NAMED_BY, WALKED_AMONG},
    top_up_entries::{Walk, entries_after},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgConnection};
use support::{
    Money, new_member, new_request_id,
    old_top_ups::{self, Left},
};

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
    old_top_ups::forgotten(money, &new_member(), AMOUNT, Left::Credited).await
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
    posts(&mut entry, key, debited, credited).await;
    entry.commit().await.unwrap();
}

async fn posts(entry: &mut PgConnection, key: &str, debited: (&str, &str), credited: (&str, &str)) {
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
    results(&["FAILED", "PENDING"]).await;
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
    let too_long = "61".repeat(256);
    for query in [
        "?size=0",
        "?size=1001",
        "?after=xyz",
        "?after=00",
        &format!("?after={too_long}"),
        "?until=",
        "?until=xyz",
        "?until=616",
        "?until=6A",
        "?until=ff",
        "?until=00",
        &format!("?until={too_long}"),
        "?until=61&until=61",
        "?requestId=r-1",
    ] {
        let (status, refused) = page(&money, query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(refused["error"], "INVALID_PAGE", "{query}");
    }
}

type Steps = &'static [(&'static str, Option<&'static str>)];
type Path = (Steps, Option<&'static str>, &'static [&'static str]);

fn cursor(key: &str) -> String {
    key.bytes().map(|byte| format!("{byte:02x}")).collect()
}

fn key_of(cursor: &str) -> String {
    let bytes = (0..cursor.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&cursor[at..at + 2], 16).unwrap())
        .collect();
    String::from_utf8(bytes).unwrap()
}

async fn journals(
    money: &Money,
    keys: &str,
    range: std::ops::RangeInclusive<i64>,
    debited: (&str, &str),
    credited: (&str, &str),
) {
    sqlx::query(
        "WITH posted AS (INSERT INTO ledger_entry (entry_key, recorded_at) \
         SELECT $1 || lpad(place::text, 6, '0'), now() FROM generate_series($2, $3) place RETURNING entry_key) \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         SELECT entry_key, account_type, account_owner, amount FROM posted \
         CROSS JOIN (VALUES ($4, $5, $8::bigint), ($6, $7, -$8::bigint)) line (account_type, account_owner, amount)",
    )
    .bind(keys)
    .bind(range.start())
    .bind(range.end())
    .bind(debited.0)
    .bind(debited.1)
    .bind(credited.0)
    .bind(credited.1)
    .bind(AMOUNT)
    .execute(money.owner.pool())
    .await
    .unwrap();
}

async fn journaled(money: &Money, after: Option<&str>, until: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM ledger_entry WHERE entry_key > coalesce($1, '') AND entry_key <= $2",
    )
    .bind(after)
    .bind(until)
    .fetch_one(money.owner.pool())
    .await
    .unwrap()
}

async fn page_of(money: &Money, size: usize, after: Option<&str>, until: Option<&str>) -> Value {
    let mut query = format!("?size={size}");
    for (name, cursor) in [("after", after), ("until", until)] {
        if let Some(cursor) = cursor {
            query.push_str(&format!("&{name}={cursor}"));
        }
    }
    let (status, answer) = page(money, &query).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

fn counts(answer: &Value) -> [i64; 4] {
    [
        answer["read"].as_i64().unwrap(),
        answer["counted"].as_i64().unwrap(),
        answer["countedOfTopUps"].as_i64().unwrap(),
        i64::try_from(answer["entries"].as_array().unwrap().len()).unwrap(),
    ]
}

fn transaction_named(answer: &Value) -> u64 {
    answer["watermark"].as_str().unwrap().parse().unwrap()
}

#[tokio::test]
async fn records_that_agree_tell_the_member_the_amount_and_the_result_and_others_tell_null() {
    let money = Money::start().await;
    let member = new_member();
    const REFUSED: Option<&str> = Some("REFUSED_CHARGE");
    const UNCONFIRMED: Option<&str> = Some("REFUND_UNCONFIRMED");
    let paths: [Path; 10] = [
        (&[], None, &[]),
        (&[("claim", None)], Some("PENDING"), &[]),
        (
            &[("claim", None), ("credit", None)],
            Some("SUCCEEDED"),
            &[""],
        ),
        (&[("claim", None), ("void", None)], Some("FAILED"), &[]),
        (&[("void", None)], Some("FAILED"), &[]),
        (&[("credit", None)], Some("SUCCEEDED"), &[""]),
        (
            &[("hold", REFUSED)],
            Some("CHARGE_REFUSED_BUT_MOVED"),
            &["held:"],
        ),
        (
            &[("void", None), ("hold", UNCONFIRMED)],
            Some("ROLLBACK_UNCONFIRMED"),
            &["held:"],
        ),
        (
            &[("hold", REFUSED), ("release", REFUSED)],
            Some("FAILED"),
            &["held:", "released:"],
        ),
        (
            &[("hold", REFUSED), ("credit", REFUSED)],
            Some("SUCCEEDED"),
            &["", "held:", "released:"],
        ),
    ];
    for (steps, result, prefixes) in paths {
        let id = new_request_id();
        for (name, held) in steps {
            step(&money, &id, &member, name, *held).await;
        }
        let told = records(&money, &[&id]).await.remove(0);
        let entries: Vec<&Value> = told["entries"].as_array().unwrap().iter().collect();
        let keys: BTreeSet<String> = entries
            .iter()
            .map(|entry| entry["entryKey"].as_str().unwrap().to_owned())
            .collect();
        let expected: BTreeSet<String> = prefixes.iter().map(|own| format!("{own}{id}")).collect();
        assert_eq!((entries.len(), keys), (expected.len(), expected), "{told}");
        assert_eq!(
            told.as_object().unwrap().get("result"),
            Some(&json!(result)),
            "{told}"
        );
        let (records, of_member, amount) = match result {
            Some(_) => ("AGREES", json!(member), json!(AMOUNT)),
            None => ("NOTHING", Value::Null, Value::Null),
        };
        assert_eq!(told["records"], records, "{told}");
        assert_eq!(told.get("membershipId"), Some(&of_member), "{told}");
        assert_eq!(told.get("amount"), Some(&amount), "{told}");
    }

    let broken = credited(&money).await;
    owner_runs(
        &money,
        "UPDATE wallet_change SET amount = amount + 1 WHERE request_id = $1",
        &broken,
    )
    .await;
    let told = records(&money, &[&broken]).await.remove(0);
    assert_eq!(told["records"], "DISAGREES");
    for field in ["membershipId", "amount", "result"] {
        assert_eq!(told.get(field), Some(&Value::Null), "{field} of {told}");
    }
}

#[tokio::test]
async fn a_page_of_an_empty_journal_has_every_field_and_no_bound() {
    let money = Money::start().await;
    let answer = page_of(&money, 10, None, None).await;
    for field in ["after", "until", "next"] {
        assert_eq!(answer.get(field), Some(&Value::Null), "{field} of {answer}");
    }
    assert_eq!(counts(&answer), [0, 0, 0, 0]);
    assert_eq!(answer["ofAnotherFlow"], 0);
    assert!(transaction_named(&answer) > 0);
}

#[tokio::test]
async fn the_pages_of_a_walk_join_and_each_counts_the_part_of_the_journal_it_read() {
    let money = Money::start().await;
    journals(&money, "k", 1..=3_000, ("BANK", ""), ("WALLET", "7")).await;
    let last = cursor("k003000");
    let (mut after, mut until): (Option<String>, Option<String>) = (None, None);
    let (mut watermark, mut keys) = (0, BTreeSet::new());
    for expected in [1_000, 1_000, 1_000, 0] {
        let answer = page_of(&money, 1_000, after.as_deref(), until.as_deref()).await;
        assert_eq!(answer.get("after"), Some(&json!(after)));
        assert_eq!(answer["until"], last.as_str());
        assert_eq!(counts(&answer), [expected; 4]);
        assert!(transaction_named(&answer) >= watermark);
        watermark = transaction_named(&answer);
        for entry in answer["entries"].as_array().unwrap() {
            assert!(keys.insert(entry["entryKey"].as_str().unwrap().to_owned()));
        }
        let next = answer["next"].as_str().map(str::to_owned);
        assert_eq!(next.is_some(), expected == 1_000);
        let read_to = key_of(next.as_deref().unwrap_or(&last));
        assert_eq!(
            journaled(&money, after.as_deref().map(key_of).as_deref(), &read_to).await,
            expected
        );
        (after, until) = (next, Some(last.clone()));
    }
    assert_eq!(after, None);
    assert_eq!(keys.len(), 3_000);
}

#[tokio::test]
async fn a_page_counts_the_entries_of_top_ups_apart_from_the_journal_it_read() {
    let money = Money::start().await;
    let payable = ("MERCHANT_PAYABLES", "9");
    journals(&money, "k", 1..=495, ("WALLET", "7"), payable).await;
    journals(&money, "k", 496..=505, ("BANK", ""), ("WALLET", "7")).await;
    journals(&money, "k", 506..=999, ("WALLET", "7"), payable).await;
    journal(&money, "opening:7", ("BANK", ""), ("WALLET", "7")).await;

    let answer = page_of(&money, 1_000, None, None).await;
    assert_eq!(counts(&answer), [1_000, 1_000, 10, 10]);
    assert_eq!(answer["ofAnotherFlow"], 1);
}

#[tokio::test]
async fn a_walk_with_a_bound_ends_while_entries_are_posted_behind_it() {
    let money = Money::start().await;
    journals(&money, "k", 1..=5, ("BANK", ""), ("WALLET", "7")).await;
    let first = page_of(&money, 2, None, None).await;
    let until = first["until"].as_str().unwrap().to_owned();
    assert_eq!(key_of(&until), "k000005");
    let (mut next, mut read, mut posted) = (first["next"].as_str().map(str::to_owned), 2, 5);
    while let Some(after) = next {
        journals(
            &money,
            "k",
            posted + 1..=posted + 3,
            ("BANK", ""),
            ("WALLET", "7"),
        )
        .await;
        posted += 3;
        assert!(posted < 20, "the walk does not end");
        let unbounded = page_of(&money, 2, Some(&after), None).await;
        assert_eq!(
            key_of(unbounded["until"].as_str().unwrap()),
            format!("k{posted:06}")
        );
        let answer = page_of(&money, 2, Some(&after), Some(&until)).await;
        assert_eq!(answer["until"], until.as_str());
        let [of_page, counted, ..] = counts(&answer);
        assert_eq!(of_page, counted);
        read += of_page;
        next = answer["next"].as_str().map(str::to_owned);
    }
    assert_eq!(read, 5);
}

#[tokio::test]
async fn a_bound_before_the_cursor_is_refused_and_one_at_the_cursor_reads_nothing() {
    let money = Money::start().await;
    journals(&money, "k", 1..=3, ("BANK", ""), ("WALLET", "7")).await;
    let (second, third) = (cursor("k000002"), cursor("k000003"));
    let (status, refused) = page(&money, &format!("?after={third}&until={second}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "INVALID_PAGE");

    let at_the_end = page_of(&money, 2, Some(&third), Some(&third)).await;
    assert_eq!(counts(&at_the_end), [0; 4]);
    assert_eq!(at_the_end["next"], Value::Null);

    let past_the_end = page_of(&money, 2, Some(&cursor("k000009")), None).await;
    assert_eq!(counts(&past_the_end), [0; 4]);
    assert_eq!(past_the_end["until"], third.as_str());
}

#[tokio::test]
async fn a_key_of_a_hundred_korean_letters_is_a_cursor_that_is_read_back() {
    let money = Money::start().await;
    let long = "\u{ac00}".repeat(100);
    let longer = format!("{long}\u{b098}");
    for key in [&long, &longer] {
        journal(&money, key, ("BANK", ""), ("WALLET", "7")).await;
    }
    let first = page_of(&money, 1, None, None).await;
    let next = first["next"].as_str().unwrap();
    assert_eq!((next.len(), key_of(next)), (600, long));
    assert_eq!(counts(&first), [1; 4]);
    let second = page_of(&money, 1, Some(next), first["until"].as_str()).await;
    assert_eq!(second["after"], next);
    assert_eq!(second["entries"][0]["entryKey"], longer.as_str());
    assert_eq!(counts(&second), [1; 4]);
}

#[tokio::test]
async fn the_count_of_a_page_ends_at_the_cursor_the_page_gives_and_not_at_what_it_read() {
    let money = Money::start().await;
    journals(&money, "k", 1..=3_000, ("BANK", ""), ("WALLET", "7")).await;
    let walk = Walk {
        after: Some("k000100".to_owned()),
        until: None,
        size: 1_000,
    };
    for (given, counted) in [("k002000", 1_900), ("k000100", 0), ("k000050", 0)] {
        let page = entries_after(money.database.pool(), CALLER, &walk, |last| {
            assert_eq!(last, "k001100");
            cursor_of(given)
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(page.next, Some(cursor(given)));
        assert_eq!((page.read, page.entries.len()), (1_000, 1_000));
        assert_eq!((page.counted, page.counted_of_top_ups), (counted, counted));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_entry_posted_between_the_page_and_its_count_is_in_neither() {
    let money = Money::start().await;
    journals(&money, "k", 1..=3, ("BANK", ""), ("WALLET", "7")).await;
    let walk = Walk {
        after: None,
        until: None,
        size: 2,
    };
    let page = entries_after(money.database.pool(), CALLER, &walk, |last| {
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(journal(
                &money,
                "k000001-between",
                ("BANK", ""),
                ("WALLET", "7"),
            ));
        });
        cursor_of(last)
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(page.next, Some(cursor("k000002")));
    assert_eq!(journaled(&money, None, "k000002").await, 3);
    assert_eq!((page.read, page.entries.len()), (2, 2));
    assert_eq!((page.counted, page.counted_of_top_ups), (2, 2));
}

#[tokio::test]
async fn a_claim_refuses_a_member_number_that_would_change_when_read_back() {
    let money = Money::start().await;
    let id = new_request_id();
    let path = format!("/ledger/top-ups/{id}/claim");
    let body = json!({"membershipId": "007", "amount": AMOUNT});
    let (status, answer) = posted(&money, ("x-jaypay-service", CALLER), &path, &body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"], "INVALID_MEMBERSHIP_ID");
    assert_eq!(record(&money, &id).await, kept("NOTHING", &[]));
}

#[tokio::test]
async fn a_missing_top_up_opener_is_not_proof_that_another_flow_claimed_it() {
    let money = Money::start().await;
    let id = new_request_id();
    let member = money.member_with_balance(0).await;
    let body = support::change_body(&id, &member, "700");
    let (status, reply) = money.post_json("/money/increase", &body).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    let answer = records(&money, &[&id]).await.remove(0);
    assert_eq!(answer["records"], "DISAGREES");
    assert_eq!(answer["openedElsewhere"], true, "{answer}");
    assert_eq!(answer["entries"], json!([]));
    assert_eq!(answer["membershipId"], Value::Null);
    owner_runs(
        &money,
        "DELETE FROM ledger_command WHERE business_id = $1",
        &id,
    )
    .await;
    let damaged = credited(&money).await;
    owner_runs(
        &money,
        "DELETE FROM ledger_top_up_opened WHERE request_id = $1",
        &damaged,
    )
    .await;
    for broken in [&id, &damaged] {
        let answer = records(&money, &[broken]).await.remove(0);
        assert_eq!(answer["records"], "DISAGREES");
        assert!(answer.get("openedElsewhere").is_none(), "{answer}");
    }
    owner_runs(
        &money,
        "UPDATE ledger_command SET operation = 'CREDIT' WHERE business_id = $1",
        &damaged,
    )
    .await;
    let answer = records(&money, &[&damaged]).await.remove(0);
    assert!(answer.get("openedElsewhere").is_none(), "{answer}");
}

const NEW_ENTRIES: &str = "/ledger/new-top-up-entries";
const BY_REQUEST_ID: &str = "/ledger/top-up-entries-by-request-id";
macro_rules! rows_of {
    ($($table:literal),+) => {
        concat!(
            "SELECT ARRAY[",
            $("(SELECT coalesce(string_agg(kept::text, ';' ORDER BY kept::text), '') FROM ", $table, " kept), ",)+
            "'']"
        )
    };
}

const KEPT_BY_THE_LEDGER: &str = rows_of!(
    "ledger_entry",
    "ledger_line",
    "ledger_command",
    "ledger_adjustment",
    "ledger_top_up_opened",
    "wallet_change",
    "wallet"
);

async fn new_page(money: &Money, caller: Option<&str>, query: &str) -> (StatusCode, Value) {
    let mut request = money
        .client()
        .get(format!("{}{NEW_ENTRIES}{query}", money.service));
    if let Some(caller) = caller {
        request = request.header("x-jaypay-service", caller);
    }
    money.send(request).await
}

async fn closed(money: &Money) {
    while !sqlx::query_scalar::<_, bool>(
        "SELECT coalesce((SELECT posting_xid FROM ledger_entry WHERE posting_xid IS NOT NULL \
         ORDER BY posting_xid DESC LIMIT 1) < pg_snapshot_xmin(pg_current_snapshot()), true)",
    )
    .fetch_one(money.owner.pool())
    .await
    .unwrap()
    {
        tokio::task::yield_now().await;
    }
}

struct WalkedByTransaction {
    found: BTreeSet<(String, String)>,
    of_another_flow: u64,
    read: u64,
    until: String,
    incarnation: Value,
}

async fn walked_by_transaction(
    money: &Money,
    size: usize,
    from: Option<&str>,
) -> WalkedByTransaction {
    let (mut after, mut until) = (from.map(str::to_owned), None::<String>);
    let (mut found, mut of_another_flow, mut read) = (BTreeSet::new(), 0, 0);
    loop {
        let mut query = format!("?size={size}");
        for (name, place) in [("after", &after), ("until", &until)] {
            if let Some(place) = place {
                query.push_str(&format!("&{name}={place}"));
            }
        }
        let (status, answer) = new_page(money, Some(CALLER), &query).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer.get("after"), Some(&json!(after)), "{answer}");
        let entries = answer["entries"].as_array().unwrap();
        assert_eq!(answer["read"], answer["counted"], "{answer}");
        assert_eq!(
            answer["countedOfTopUps"].as_u64(),
            u64::try_from(entries.len()).ok(),
            "{answer}"
        );
        assert_eq!(answer["entriesWithoutATransactionId"], false, "{answer}");
        for entry in entries {
            let text = |field: &str| entry[field].as_str().unwrap().to_owned();
            assert!(text("postingXid").parse::<u64>().is_ok(), "{entry}");
            assert!(text("recordedAt").len() > 10 && entry["lines"].is_array());
            assert!(found.insert((text("requestId"), text("entryKey"))));
        }
        of_another_flow += answer["ofAnotherFlow"].as_u64().unwrap();
        read += answer["read"].as_u64().unwrap();
        let told = answer["until"].as_str().unwrap().to_owned();
        assert!(until.is_none_or(|until| until == told), "{answer}");
        until = Some(told);
        match answer["next"].as_str() {
            Some(next) => after = Some(next.to_owned()),
            None => {
                return WalkedByTransaction {
                    found,
                    of_another_flow,
                    read,
                    until: until.unwrap(),
                    incarnation: answer["incarnation"].clone(),
                };
            }
        }
    }
}

async fn told_alike_by_both_walks(money: &Money) -> (BTreeSet<(String, String)>, u64) {
    closed(money).await;
    let journaled: i64 = sqlx::query_scalar("SELECT count(*) FROM ledger_entry")
        .fetch_one(money.owner.pool())
        .await
        .unwrap();
    let by_key = walked(money, 1_000).await;
    for size in [1, 2, 1_000] {
        let by_transaction = walked_by_transaction(money, size, None).await;
        assert_eq!(by_transaction.found, by_key.0, "{size}");
        assert_eq!(by_transaction.of_another_flow, by_key.1, "{size}");
        assert_eq!(i64::try_from(by_transaction.read).unwrap(), journaled);
    }
    by_key
}

struct Journal {
    ours: String,
    reviewed: String,
    old: String,
    adjustment: String,
    of_another: String,
}

async fn a_journal_of_every_flow(money: &Money) -> Journal {
    let ours = credited(money).await;
    let (reviewed, refused) = (new_request_id(), Some("REFUSED_CHARGE"));
    let member = new_member();
    step(money, &reviewed, &member, "hold", refused).await;
    step(money, &reviewed, &member, "credit", refused).await;
    let old = credited_by_money_service(money).await;
    let (status, adjusted) = posted(
        money,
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
    journal(money, "opening:7", ("BANK", ""), ("WALLET", "7")).await;
    journal(money, "payout:1", ("MERCHANT_PAYABLES", "9"), ("BANK", "")).await;
    let of_another = credited(money).await;
    owner_runs(
        money,
        "UPDATE ledger_top_up_opened SET opened_by = 'another' WHERE request_id = $1",
        &of_another,
    )
    .await;
    Journal {
        ours,
        reviewed,
        old,
        adjustment: adjusted["entryKey"].as_str().unwrap().to_owned(),
        of_another,
    }
}

async fn broken(money: &Money, journal_of: &Journal) -> (String, String) {
    owner_runs(
        money,
        "UPDATE ledger_command SET entry_keys = ARRAY['other'] WHERE scope = 'ADJUSTMENT' AND business_id = $1",
        &journal_of.adjustment,
    )
    .await;
    owner_runs(
        money,
        "DELETE FROM wallet_change WHERE request_id = $1",
        &journal_of.old,
    )
    .await;
    journal(money, "opening:8", ("BANK", ""), ("WALLET", "9")).await;
    let orphan = new_request_id();
    let orphan_hold = format!("held:{orphan}");
    journal(
        money,
        &orphan_hold,
        ("BANK", ""),
        ("RECHARGE_SUSPENSE", &orphan),
    )
    .await;
    (orphan, orphan_hold)
}

#[tokio::test]
async fn the_walk_by_transaction_tells_the_entries_that_the_walk_by_key_tells() {
    let money = Money::start().await;
    let flows = a_journal_of_every_flow(&money).await;
    let (hold, release) = (
        format!("held:{}", flows.reviewed),
        format!("released:{}", flows.reviewed),
    );
    let of_top_ups = [
        (flows.ours.as_str(), flows.ours.as_str()),
        (&flows.reviewed, &flows.reviewed),
        (&flows.reviewed, &hold),
        (&flows.reviewed, &release),
    ];
    assert_eq!(
        told_alike_by_both_walks(&money).await,
        (found(&of_top_ups), 4)
    );

    let (orphan, orphan_hold) = broken(&money, &flows).await;
    let mut told = of_top_ups.to_vec();
    told.extend([
        (flows.old.as_str(), flows.old.as_str()),
        (&flows.adjustment, &flows.adjustment),
        ("opening:8", "opening:8"),
        (&orphan, &orphan_hold),
    ]);
    assert_eq!(told_alike_by_both_walks(&money).await, (found(&told), 2));
}

async fn named(money: &Money, ids: &[&str]) -> Value {
    let (status, answer) = posted(
        money,
        ("x-jaypay-service", CALLER),
        BY_REQUEST_ID,
        &json!({"requestIds": ids}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

#[tokio::test]
async fn the_entries_named_for_a_request_id_are_those_the_walk_names_with_it() {
    let money = Money::start().await;
    let flows = a_journal_of_every_flow(&money).await;
    let (orphan, orphan_hold) = broken(&money, &flows).await;
    let debited = new_request_id();
    journal(&money, &debited, ("BANK", ""), ("WALLET", "7")).await;
    owner_runs(
        &money,
        "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
         VALUES ($1, 7, 'DECREASE', 3000, 'SUCCEEDED', now())",
        &debited,
    )
    .await;
    let held_before = new_request_id();
    let named_like_it = format!("{held_before}-held");
    journal(
        &money,
        &named_like_it,
        ("BANK", ""),
        ("RECHARGE_SUSPENSE", &held_before),
    )
    .await;
    let payment = new_request_id();
    journal(
        &money,
        &payment,
        ("WALLET", "7"),
        ("MERCHANT_PAYABLES", "9"),
    )
    .await;
    let unknown = new_request_id();
    journal(
        &money,
        "held-for-nobody",
        ("BANK", ""),
        ("RECHARGE_SUSPENSE", ""),
    )
    .await;
    let longest = "\u{ac00}".repeat(255);
    journal(&money, &longest, ("BANK", ""), ("WALLET", "7")).await;
    closed(&money).await;

    let walk = walked_by_transaction(&money, 1_000, None).await;
    let ids = [
        unknown.as_str(),
        &flows.reviewed,
        &flows.ours,
        &flows.old,
        &flows.adjustment,
        &flows.of_another,
        &orphan,
        &debited,
        &held_before,
        &named_like_it,
        &payment,
        "opening:8",
        "opening:7",
        "",
        &longest,
    ];
    let answer = named(&money, &ids).await;
    let top_ups = answer["topUps"].as_array().unwrap();
    assert_eq!(top_ups.len(), ids.len(), "{answer}");
    let mut told_for = Vec::new();
    for (id, top_up) in ids.iter().zip(top_ups) {
        assert_eq!(top_up["requestId"], *id, "{answer}");
        let keys: Vec<String> = top_up["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                assert_eq!(entry["requestId"], *id, "{entry}");
                assert!(entry["recordedAt"].is_string() && entry["lines"][1].is_object());
                entry["entryKey"].as_str().unwrap().to_owned()
            })
            .collect();
        let in_the_order_of_the_keys: Vec<String> = sqlx::query_scalar(
            "SELECT entry_key::text FROM ledger_entry WHERE entry_key = ANY($1) ORDER BY entry_key",
        )
        .bind(&keys)
        .fetch_all(money.owner.pool())
        .await
        .unwrap();
        assert_eq!(keys, in_the_order_of_the_keys, "{id}");
        let by_the_walk: BTreeSet<&str> = walk
            .found
            .iter()
            .filter(|(request_id, _)| request_id == id)
            .map(|(_, key)| key.as_str())
            .collect();
        assert_eq!(
            keys.iter().map(String::as_str).collect::<BTreeSet<_>>(),
            by_the_walk,
            "{id}"
        );
        told_for.push(keys.len());
    }
    assert_eq!(told_for, [0, 3, 1, 1, 1, 0, 1, 1, 1, 0, 0, 1, 0, 1, 1]);
    assert_eq!(top_ups[6]["entries"][0]["entryKey"], orphan_hold.as_str());
    assert_eq!(top_ups[8]["entries"][0]["entryKey"], named_like_it.as_str());
    assert_eq!(record(&money, &debited).await, kept("DISAGREES", &[]));
    assert!(
        answer["incarnation"]
            .as_str()
            .is_some_and(|told| told.len() == 36)
    );
    assert_eq!(answer["incarnation"], walk.incarnation);
    assert!(answer["readAt"].is_string());
    assert!(
        answer["watermark"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            > 0
    );
}

#[tokio::test]
async fn a_top_up_whose_transaction_commits_late_holds_the_bound_and_is_told_once_it_ended() {
    let money = Money::start().await;
    closed(&money).await;
    let from = walked_by_transaction(&money, 10, None).await.until;
    let (early, late) = (new_request_id(), new_request_id());
    let mut open = money.owner.pool().begin().await.unwrap();
    posts(&mut open, &early, ("BANK", ""), ("WALLET", "7")).await;
    let held: u64 = sqlx::query_scalar::<_, String>("SELECT pg_current_xact_id()::text")
        .fetch_one(&mut *open)
        .await
        .unwrap()
        .parse()
        .unwrap();
    journal(&money, &late, ("BANK", ""), ("WALLET", "7")).await;
    let of_the_late: String =
        sqlx::query_scalar("SELECT posting_xid::text FROM ledger_entry WHERE entry_key = $1")
            .bind(&late)
            .fetch_one(money.owner.pool())
            .await
            .unwrap();
    assert!(of_the_late.parse::<u64>().unwrap() > held);

    let while_open = walked_by_transaction(&money, 10, Some(&from)).await;
    assert_eq!((while_open.found.len(), while_open.read), (0, 0));
    assert!(while_open.until.parse::<u64>().unwrap() <= held);
    let (status, named_while_open) = posted(
        &money,
        ("x-jaypay-service", CALLER),
        BY_REQUEST_ID,
        &json!({"requestIds": [early, late]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{named_while_open}");
    assert_eq!(named_while_open["topUps"][0]["entries"], json!([]));
    assert_eq!(
        named_while_open["topUps"][1]["entries"][0]["entryKey"],
        late.as_str()
    );

    open.commit().await.unwrap();
    closed(&money).await;
    let after = walked_by_transaction(&money, 1, Some(&while_open.until)).await;
    assert_eq!(after.found, found(&[(&early, &early), (&late, &late)]));
    assert_eq!(after.read, 2);
}

#[tokio::test]
async fn a_ledger_that_went_back_refuses_the_walk_by_transaction() {
    let money = Money::start().await;
    let (first, second) = (credited(&money).await, credited(&money).await);
    closed(&money).await;
    let (status, answer) = new_page(&money, Some(CALLER), "").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let now: u64 = answer["watermark"].as_str().unwrap().parse().unwrap();
    let ahead = now + 1_000_000;
    for query in [
        format!("?after={ahead}"),
        format!("?after={ahead}.61"),
        format!("?after={ahead}&until={ahead}"),
        format!("?until={ahead}"),
        format!("?after=1&until={}", u64::MAX),
    ] {
        let (status, refused) = new_page(&money, Some(CALLER), &query).await;
        assert_eq!(status, StatusCode::CONFLICT, "{query} {refused}");
        assert_eq!(refused["error"], "LEDGER_WENT_BACK", "{query}");
    }

    owner_runs(
        &money,
        "UPDATE ledger_entry SET posting_xid = '900000000'::xid8 WHERE entry_key = $1",
        &first,
    )
    .await;
    for query in ["", "?after=3"] {
        let (status, refused) = new_page(&money, Some(CALLER), query).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "LEDGER_WENT_BACK");
    }
    let answer = named(&money, &[&first, &second]).await;
    for (place, id) in [&first, &second].into_iter().enumerate() {
        assert_eq!(
            answer["topUps"][place]["entries"][0]["entryKey"],
            id.as_str()
        );
    }
}

#[tokio::test]
async fn an_entry_from_before_the_transaction_id_is_named_for_its_request_and_left_out_of_the_walk()
{
    let money = Money::start().await;
    let (before, since) = (credited(&money).await, credited(&money).await);
    closed(&money).await;
    money
        .execute(&format!(
            "ALTER TABLE ledger_entry DROP CONSTRAINT ledger_entry_posted_under_a_transaction_id; \
             UPDATE ledger_entry SET posting_xid = NULL WHERE entry_key = '{before}'; \
             ALTER TABLE ledger_entry ADD CONSTRAINT ledger_entry_posted_under_a_transaction_id \
               CHECK (posting_xid IS NOT NULL) NOT VALID"
        ))
        .await;

    let (status, answer) = new_page(&money, Some(CALLER), "?size=100").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["entries"].as_array().unwrap().len(), 1, "{answer}");
    assert_eq!(answer["entries"][0]["entryKey"], since.as_str());
    assert_eq!(answer["entriesWithoutATransactionId"], true);
    let answer = named(&money, &[&before]).await;
    assert_eq!(
        answer["topUps"][0]["entries"][0]["entryKey"],
        before.as_str()
    );
}

#[tokio::test]
async fn only_the_service_of_the_top_ups_may_ask_the_two_new_questions_and_only_in_their_form() {
    let money = Money::start().await;
    let ids = |count: usize| (0..count).map(|_| new_request_id()).collect::<Vec<_>>();
    let one = json!({"requestIds": ids(1)});
    for caller in ["payment-service", "remittance-service", "money-service"] {
        let (status, refused) = new_page(&money, Some(caller), "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "TOP_UPS_NOT_FOR_THIS_SERVICE");
        let (status, refused) =
            posted(&money, ("x-jaypay-service", caller), BY_REQUEST_ID, &one).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "TOP_UPS_NOT_FOR_THIS_SERVICE");
    }
    let (status, refused) = new_page(&money, None, "").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "SERVICE_NOT_NAMED");
    let (status, refused) = posted(
        &money,
        ("x-jaypay-staff", "operator-kim"),
        BY_REQUEST_ID,
        &one,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "SERVICE_NOT_NAMED");

    let twice = new_request_id();
    for wrong in [
        json!({}),
        json!({"requestIds": null}),
        json!({"requestIds": "r-1"}),
        json!({"requestIds": []}),
        json!({"requestIds": [twice, twice]}),
        json!({"requestIds": ["a".repeat(256)]}),
        json!({"requestIds": ["a\u{0}b"]}),
        json!({"requestIds": [7]}),
        json!({"requestIds": [null]}),
        json!({"requestIds": ids(201)}),
    ] {
        let (status, refused) =
            posted(&money, ("x-jaypay-service", CALLER), BY_REQUEST_ID, &wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong} {refused}");
        assert_eq!(refused["error"], "INVALID_REQUEST_IDS", "{wrong}");
    }
    let most: Vec<String> = ids(200);
    let asked: Vec<&str> = most.iter().map(String::as_str).collect();
    let answer = named(&money, &asked).await;
    let told: Vec<&str> = answer["topUps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|top_up| {
            assert_eq!(top_up["entries"], json!([]));
            top_up["requestId"].as_str().unwrap()
        })
        .collect();
    assert_eq!(told, asked);

    let too_long = "61".repeat(256);
    for query in [
        "?size=0",
        "?size=1001",
        "?size=ten",
        "?size=1&size=1",
        "?after=",
        "?after=abc",
        "?after=-1",
        "?after=007",
        "?after=18446744073709551616",
        "?after=5.",
        "?after=5.6A",
        "?after=5.ff",
        "?after=5&after=5",
        &format!("?after=5.{too_long}"),
        "?until=",
        "?until=5.61",
        "?until=05",
        "?until=5&until=5",
        "?after=6&until=5",
        "?after=5.61&until=5",
        "?requestId=r-1",
    ] {
        let (status, refused) = new_page(&money, Some(CALLER), query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query} {refused}");
        assert_eq!(refused["error"], "INVALID_PAGE", "{query}");
    }
}

async fn kept_by_the_ledger(money: &Money) -> Vec<String> {
    sqlx::query_scalar(KEPT_BY_THE_LEDGER)
        .fetch_one(money.owner.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn the_two_new_questions_change_no_row_of_the_ledger() {
    let money = Money::start().await;
    let flows = a_journal_of_every_flow(&money).await;
    let (orphan, _) = broken(&money, &flows).await;
    closed(&money).await;
    let before = kept_by_the_ledger(&money).await;
    assert!(before.iter().take(6).all(|rows| !rows.is_empty()));

    assert_eq!(walked_by_transaction(&money, 2, None).await.found.len(), 8);
    named(
        &money,
        &[&flows.ours, &flows.old, &orphan, &new_request_id()],
    )
    .await;
    let (status, _) = new_page(&money, Some(CALLER), "?after=1&until=18446744073709551615").await;
    assert_eq!(status, StatusCode::CONFLICT);

    assert_eq!(kept_by_the_ledger(&money).await, before);
}

#[tokio::test]
async fn the_two_new_questions_find_every_row_by_an_index() {
    let money = Money::start().await;
    let mut session = money.database.pool().acquire().await.unwrap();
    sqlx::query("SET enable_seqscan = off")
        .execute(&mut *session)
        .await
        .unwrap();
    for question in [WALKED_AMONG, COUNTED_BETWEEN, NAMED_BY] {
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
}
