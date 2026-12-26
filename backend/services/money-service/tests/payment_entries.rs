mod support;

use std::sync::atomic::{AtomicUsize, Ordering};

use money_service::{
    adapter::{
        new_entries::{Place, Walk},
        payment_entries::{Counted, counted_between, entries_after},
    },
    domain::{Account, Entry, Line, Payee, PaymentRefund, checkpoint::PostingXid},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Transaction};
use support::{Money, Postgres, new_member, new_request_id, payment_body};
use testcontainers::core::ExecCommand;

const CALLER: &str = "payment-service";
const PATH: &str = "/ledger/payment-entries";
const PRICE: i64 = 300;
const WALLET: &str = "WALLET";
const PAYABLES: &str = "MERCHANT_PAYABLES";
const RECEIVABLES: &str = "MERCHANT_RECEIVABLES";
const UNDONE_BEFORE_THE_CRASH: usize = 20;

type Movement<'a> = (&'a str, &'a str);

async fn asked(money: &Money, caller: &str, query: &str) -> (StatusCode, Value) {
    money
        .send(
            money
                .client()
                .get(format!("{}{PATH}{query}", money.service))
                .header("x-jaypay-service", caller),
        )
        .await
}

async fn page(money: &Money, size: usize, after: Option<&str>, until: Option<&str>) -> Value {
    let mut query = format!("?size={size}");
    for (name, place) in [("after", after), ("until", until)] {
        if let Some(place) = place {
            query.push_str(&format!("&{name}={place}"));
        }
    }
    let (status, answer) = asked(money, CALLER, &query).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer.get("after"), Some(&json!(after)));
    answer
}

fn text(answer: &Value, field: &str) -> String {
    answer[field]
        .as_str()
        .unwrap_or_else(|| panic!("{field} of {answer}"))
        .to_owned()
}

fn number(answer: &Value, field: &str) -> u64 {
    text(answer, field).parse().unwrap()
}

fn keys(answer: &Value) -> Vec<String> {
    keys_of(answer, "entries")
}

fn refund_keys(answer: &Value) -> Vec<String> {
    let refunds = keys_of(answer, "refundEntries");
    assert_eq!(
        answer["countedOfRefunds"].as_u64(),
        u64::try_from(refunds.len()).ok(),
        "{answer}"
    );
    refunds
}

fn keys_of(answer: &Value, list: &str) -> Vec<String> {
    answer[list]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| text(entry, "entryKey"))
        .collect()
}

fn hex(key: &str) -> String {
    key.bytes().map(|byte| format!("{byte:02x}")).collect()
}

fn counts(answer: &Value) -> [i64; 4] {
    ["read", "counted", "countedOfPayments", "ofAnotherFlow"]
        .map(|field| answer[field].as_i64().unwrap())
}

struct Walked {
    keys: Vec<String>,
    refund_keys: Vec<String>,
    read: i64,
    until: String,
}

async fn walked(money: &Money, size: usize, from: Option<&str>) -> Walked {
    let (mut after, mut until) = (from.map(str::to_owned), None);
    let (mut found, mut refunds, mut read) = (Vec::new(), Vec::new(), 0);
    loop {
        let answer = page(money, size, after.as_deref(), until.as_deref()).await;
        let [of_page, counted, of_payments, _] = counts(&answer);
        assert_eq!(of_page, counted, "{answer}");
        assert_eq!(
            usize::try_from(of_payments).unwrap(),
            keys(&answer).len(),
            "{answer}"
        );
        if let Some(until) = &until {
            assert_eq!(&text(&answer, "until"), until);
        }
        found.extend(keys(&answer));
        refunds.extend(refund_keys(&answer));
        read += of_page;
        until = Some(text(&answer, "until"));
        match answer["next"].as_str() {
            Some(next) => after = Some(next.to_owned()),
            None => {
                return Walked {
                    keys: found,
                    refund_keys: refunds,
                    read,
                    until: until.unwrap(),
                };
            }
        }
    }
}

async fn posts(to: &mut PgConnection, key: &str, debited: Movement<'_>, credited: Movement<'_>) {
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
        .bind(key)
        .execute(&mut *to)
        .await
        .unwrap();
    for ((account, owner), amount) in [(debited, PRICE), (credited, -PRICE)] {
        sqlx::query(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ($1, $2, $3, $4)",
        )
        .bind(key)
        .bind(account)
        .bind(owner)
        .bind(amount)
        .execute(&mut *to)
        .await
        .unwrap();
    }
}

async fn opened(money: &Money) -> Transaction<'static, sqlx::Postgres> {
    money.owner.pool().begin().await.unwrap()
}

async fn posted(money: &Money, entries: &[(&str, Movement<'_>, Movement<'_>)]) {
    let mut together = opened(money).await;
    for (key, debited, credited) in entries {
        posts(&mut together, key, *debited, *credited).await;
    }
    together.commit().await.unwrap();
}

async fn paid_in_the_journal(money: &Money, names: &[&str]) {
    let entries: Vec<_> = names
        .iter()
        .map(|key| (*key, (WALLET, "7"), (PAYABLES, "9")))
        .collect();
    posted(money, &entries).await;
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

async fn transaction_of(money: &Money, key: &str) -> u64 {
    sqlx::query_scalar::<_, String>(
        "SELECT posting_xid::text FROM ledger_entry WHERE entry_key = $1",
    )
    .bind(key)
    .fetch_one(money.owner.pool())
    .await
    .unwrap()
    .parse()
    .unwrap()
}

async fn owner_runs(money: &Money, sql: &'static str, bound: &str) {
    let changed = sqlx::query(sql)
        .bind(bound)
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert!(changed.rows_affected() > 0, "{sql}");
}

async fn done(money: &Money, caller: &str, path: &str, body: &Value) -> Value {
    let (status, answer) = money
        .send(
            money
                .client()
                .post(format!("{}{path}", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-service", caller)
                .header("x-jaypay-staff", "operator-kim")
                .body(body.to_string()),
        )
        .await;
    assert!(status.is_success(), "{path} {answer}");
    answer
}

async fn paid(money: &Money, id: &str, payer: &str, merchant: &str, fee: i64) {
    let body = payment_body(id, payer, merchant, PRICE, &fee.to_string());
    let body = serde_json::from_str(&body).unwrap();
    done(money, CALLER, "/money/decrease", &body).await;
}

#[tokio::test]
async fn a_walk_tells_the_payments_among_the_new_entries_and_counts_every_entry_it_read() {
    let money = Money::start().await;
    let payer = money.member_with_balance(5_000).await;
    let merchant = new_member();
    closed(&money).await;
    let from = walked(&money, 100, None).await.until;

    paid(&money, "payment-1-decrease", &payer, &merchant, 9).await;
    let topped_up = new_request_id();
    money
        .applied("/money/increase", &topped_up, &payer, 40)
        .await;
    paid(&money, "payment-2-decrease", &payer, &merchant, 0).await;
    closed(&money).await;

    let answer = page(&money, 100, Some(&from), None).await;
    assert_eq!(counts(&answer), [3, 3, 2, 0], "{answer}");
    assert_eq!(answer.get("next"), Some(&Value::Null));
    assert_eq!(answer["until"], answer["watermark"]);
    assert_eq!(answer["entriesWithoutATransactionId"], false);
    assert!(text(&answer, "incarnation").len() == 36);
    assert_eq!(
        keys(&answer),
        ["payment-1-decrease", "payment-2-decrease"],
        "{answer}"
    );
    let first = &answer["entries"][0];
    assert_eq!(
        first["postingXid"],
        transaction_of(&money, "payment-1-decrease")
            .await
            .to_string()
    );
    assert!(first["recordedAt"].is_string());
    assert_eq!(first["lineCount"], 3);
    assert_eq!(
        first["lines"],
        json!([
            {"accountType": "WALLET", "accountOwner": payer, "currency": "KRW", "amount": PRICE},
            {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "currency": "KRW", "amount": -291},
            {"accountType": "FEE_REVENUE", "accountOwner": "", "currency": "KRW", "amount": -9},
        ])
    );
    assert!(!answer.to_string().contains(&topped_up), "{answer}");

    let again = walked(&money, 100, Some(&text(&answer, "until"))).await;
    assert_eq!((again.keys, again.read), (Vec::new(), 0));
}

#[tokio::test]
async fn a_transaction_left_open_holds_the_bound_and_its_entry_is_read_once_it_ended() {
    let money = Money::start().await;
    closed(&money).await;
    let from = walked(&money, 10, None).await.until;
    let mut late = opened(&money).await;
    posts(
        &mut late,
        "payment-1-decrease",
        (WALLET, "7"),
        (PAYABLES, "9"),
    )
    .await;
    let held: String = sqlx::query_scalar("SELECT pg_current_xact_id()::text")
        .fetch_one(&mut *late)
        .await
        .unwrap();
    paid_in_the_journal(&money, &["payment-2-decrease"]).await;
    assert!(transaction_of(&money, "payment-2-decrease").await > held.parse().unwrap());

    let while_open = walked(&money, 10, Some(&from)).await;
    assert_eq!((while_open.keys, while_open.read), (Vec::new(), 0));
    let is_held = |until: &str| until.parse::<u64>().unwrap() <= held.parse().unwrap();
    assert!(is_held(&while_open.until), "{} {held}", while_open.until);
    let still = walked(&money, 10, Some(&while_open.until)).await;
    assert_eq!(still.read, 0);
    assert!(is_held(&still.until), "{} {held}", still.until);

    late.commit().await.unwrap();
    closed(&money).await;
    let after = walked(&money, 10, Some(&while_open.until)).await;
    assert_eq!(after.keys, ["payment-1-decrease", "payment-2-decrease"]);
}

#[tokio::test]
async fn walks_beside_payments_that_commit_in_any_order_tell_each_payment_once() {
    let money = Money::start().await;
    let (payer, merchant) = (money.member_with_balance(100_000).await, new_member());
    let writers = 4;
    let of_a_writer = 15;
    let working = AtomicUsize::new(writers);
    let writes = |writer: usize| {
        let (money, payer, merchant, working) = (&money, &payer, &merchant, &working);
        async move {
            for n in 0..of_a_writer {
                let id = format!("payment-{}-decrease", 1 + writer * of_a_writer + n);
                paid(money, &id, payer, merchant, 9).await;
            }
            working.fetch_sub(1, Ordering::SeqCst);
        }
    };
    let walking = async {
        let (mut from, mut told, mut walks_with_some) = (None, Vec::new(), 0);
        loop {
            let ended = working.load(Ordering::SeqCst) == 0;
            if ended {
                closed(&money).await;
            }
            let walk = walked(&money, 3, from.as_deref()).await;
            walks_with_some += usize::from(!walk.keys.is_empty());
            told.extend(walk.keys);
            from = Some(walk.until);
            if ended {
                return (told, walks_with_some);
            }
        }
    };
    let ((mut told, walks_with_some), ..) =
        tokio::join!(walking, writes(0), writes(1), writes(2), writes(3));

    let mut expected: Vec<String> = (1..=writers * of_a_writer)
        .map(|n| format!("payment-{n}-decrease"))
        .collect();
    expected.sort();
    told.sort();
    assert_eq!(told, expected);
    assert!(walks_with_some > 1);
}

async fn posted_in(
    owner: &mut PgConnection,
    key: &str,
    debited: Movement<'_>,
    credited: Movement<'_>,
) {
    let mut together = owner.begin().await.unwrap();
    posts(&mut together, key, debited, credited).await;
    together.commit().await.unwrap();
}

async fn server_killed(postgres: &Postgres) {
    let mut killed = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let process: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut killed)
        .await
        .unwrap();
    let mut kill = postgres
        .container
        .exec(ExecCommand::new([
            "kill".to_owned(),
            "-9".to_owned(),
            process.to_string(),
        ]))
        .await
        .unwrap();
    kill.stdout_to_vec().await.unwrap();
    assert_eq!(kill.exit_code().await.unwrap(), Some(0));
    assert!(sqlx::query("SELECT 1").execute(&mut killed).await.is_err());
    while PgConnection::connect(&postgres.owner_url).await.is_err() {
        tokio::task::yield_now().await;
    }
}

async fn a_place_kept_before_a_crash_is_before_what_is_posted_after_it(asks_for_the_bound: bool) {
    let postgres = Postgres::start().await;
    let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
    for setting in [
        "ALTER SYSTEM SET wal_writer_delay = '10s'",
        "ALTER SYSTEM SET autovacuum = off",
        "ALTER SYSTEM SET synchronous_commit = off",
        "SELECT pg_reload_conf()",
        "CHECKPOINT",
    ] {
        sqlx::query(setting).execute(&mut owner).await.unwrap();
    }
    for n in 0..UNDONE_BEFORE_THE_CRASH {
        let mut undone = owner.begin().await.unwrap();
        let key = format!("undone-{n}");
        posts(&mut undone, &key, (WALLET, "7"), (PAYABLES, "9")).await;
        undone.rollback().await.unwrap();
    }
    let last_given: String =
        sqlx::query_scalar("SELECT pg_snapshot_xmin(pg_current_snapshot())::text")
            .fetch_one(&mut owner)
            .await
            .unwrap();
    let walk = Walk {
        after: None,
        until: asks_for_the_bound.then(|| PostingXid::named(&last_given).unwrap()),
        size: 10,
    };
    let before = entries_after(postgres.database().await.pool(), &walk)
        .await
        .unwrap();
    assert!(before.walked.until >= PostingXid::named(&last_given).unwrap());

    server_killed(&postgres).await;
    let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let key = "payment-1-decrease";
    posted_in(&mut owner, key, (WALLET, "7"), (PAYABLES, "9")).await;
    for n in 0..UNDONE_BEFORE_THE_CRASH {
        let key = format!("topped-up-{n}");
        posted_in(&mut owner, &key, ("BANK", ""), (WALLET, "7")).await;
    }

    let next = Walk {
        after: Some(Place::before(before.walked.until)),
        until: None,
        size: 100,
    };
    let after = entries_after(postgres.database().await.pool(), &next)
        .await
        .unwrap();
    let told: Vec<&str> = after
        .of_payments
        .iter()
        .map(|payment| payment.entry.key.as_str())
        .collect();
    assert_eq!(told, [key], "{:?} {:?}", before.walked, after.walked);
}

#[tokio::test]
async fn the_bound_a_walk_was_told_outlives_a_crash_of_the_server() {
    a_place_kept_before_a_crash_is_before_what_is_posted_after_it(false).await;
}

#[tokio::test]
async fn a_bound_the_caller_named_itself_outlives_a_crash_of_the_server() {
    a_place_kept_before_a_crash_is_before_what_is_posted_after_it(true).await;
}

#[tokio::test]
async fn a_transaction_rolled_back_frees_the_bound_and_leaves_nothing_to_read() {
    let money = Money::start().await;
    closed(&money).await;
    let from = walked(&money, 10, None).await.until;
    let mut undone = opened(&money).await;
    posts(
        &mut undone,
        "payment-1-decrease",
        (WALLET, "7"),
        (PAYABLES, "9"),
    )
    .await;
    paid_in_the_journal(&money, &["payment-2-decrease"]).await;
    undone.rollback().await.unwrap();
    closed(&money).await;

    let after = walked(&money, 10, Some(&from)).await;
    assert_eq!(after.keys, ["payment-2-decrease"]);
}

#[tokio::test]
async fn an_entry_posted_behind_the_bound_waits_for_the_next_walk() {
    let money = Money::start().await;
    paid_in_the_journal(&money, &["payment-1-decrease"]).await;
    paid_in_the_journal(&money, &["payment-2-decrease"]).await;
    closed(&money).await;
    let first = page(&money, 1, None, None).await;
    let (next, until) = (text(&first, "next"), text(&first, "until"));
    paid_in_the_journal(&money, &["payment-3-decrease"]).await;
    closed(&money).await;

    let second = page(&money, 1, Some(&next), Some(&until)).await;
    let third = page(&money, 1, Some(&text(&second, "next")), Some(&until)).await;
    assert_eq!(
        [keys(&first), keys(&second), keys(&third)].concat(),
        ["payment-1-decrease", "payment-2-decrease"]
    );
    assert_eq!(third["until"], until.as_str());
    assert!(number(&third, "watermark") > number(&third, "until"));
    assert_eq!(third["next"], Value::Null);
    assert_eq!(counts(&third), [0; 4]);

    let following = walked(&money, 1, Some(&until)).await;
    assert_eq!(following.keys, ["payment-3-decrease"]);
}

#[tokio::test]
async fn entries_of_one_transaction_across_a_page_are_neither_left_out_nor_told_twice() {
    let money = Money::start().await;
    paid_in_the_journal(&money, &["payment-0-decrease"]).await;
    let together: Vec<String> = (1..=7).map(|n| format!("payment-{n}-decrease")).collect();
    let mut reversed: Vec<&str> = together.iter().map(String::as_str).collect();
    reversed.reverse();
    paid_in_the_journal(&money, &reversed).await;
    paid_in_the_journal(&money, &["payment-8-decrease"]).await;
    closed(&money).await;

    let expected: Vec<String> = (0..=8).map(|n| format!("payment-{n}-decrease")).collect();
    for size in 1..=10 {
        let walk = walked(&money, size, None).await;
        assert_eq!((walk.keys, walk.read), (expected.clone(), 9), "{size}");
    }
}

#[tokio::test]
async fn the_count_of_a_page_ends_at_the_places_it_is_given_also_inside_a_transaction() {
    let money = Money::start().await;
    let names = [
        "payment-1-decrease",
        "payment-2-decrease",
        "refund:1:1",
        "topped-up",
    ];
    posted(
        &money,
        &[
            (names[0], (WALLET, "7"), (PAYABLES, "9")),
            (names[1], (WALLET, "7"), (PAYABLES, "9")),
            (names[2], (PAYABLES, "9"), (WALLET, "7")),
            (names[3], ("BANK", ""), (WALLET, "7")),
        ],
    )
    .await;
    paid_in_the_journal(&money, &["payment-3-decrease"]).await;
    let (together, alone) = (
        transaction_of(&money, names[0]).await,
        transaction_of(&money, "payment-3-decrease").await,
    );
    let place = |transaction: u64, key: Option<&str>| {
        let text = match key {
            Some(key) => format!("{transaction}.{}", hex(key)),
            None => transaction.to_string(),
        };
        let place = Place::named(&text).unwrap();
        assert_eq!(place.text(), text);
        place
    };
    let mut reader = opened(&money).await;
    for (from, to, counted) in [
        (place(0, None), place(together, None), (0, 0, 0)),
        (place(0, None), place(together, Some(names[0])), (1, 1, 0)),
        (
            place(together, None),
            place(together, Some(names[3])),
            (4, 2, 1),
        ),
        (
            place(together, Some(names[0])),
            place(together, Some(names[1])),
            (1, 1, 0),
        ),
        (
            place(together, Some(names[1])),
            place(alone, None),
            (2, 0, 1),
        ),
        (
            place(together, Some(names[1])),
            place(alone + 1, None),
            (3, 1, 1),
        ),
        (place(alone, None), place(together, None), (0, 0, 0)),
    ] {
        let (entries, of_payments, of_refunds) = counted;
        assert_eq!(
            counted_between(&mut reader, &from, &to).await.unwrap(),
            Counted {
                entries,
                of_payments,
                of_refunds,
            },
            "{from:?} {to:?}"
        );
    }
}

#[tokio::test]
async fn transaction_ids_are_ordered_as_numbers_and_not_as_text() {
    let money = Money::start().await;
    paid_in_the_journal(&money, &["payment-1-decrease"]).await;
    paid_in_the_journal(&money, &["payment-2-decrease"]).await;
    owner_runs(
        &money,
        "UPDATE ledger_entry SET posting_xid = CASE entry_key WHEN $1 THEN '99'::xid8 ELSE '100'::xid8 END",
        "payment-1-decrease",
    )
    .await;

    let expected = ["payment-1-decrease", "payment-2-decrease"];
    assert_eq!(walked(&money, 1, None).await.keys, expected);
    assert_eq!(walked(&money, 1, Some("99")).await.keys, expected);
    assert_eq!(walked(&money, 1, Some("100")).await.keys, expected[1..]);
    let bounded = page(&money, 10, Some("9"), Some("100")).await;
    assert_eq!(keys(&bounded), expected[..1]);
}

#[tokio::test]
async fn an_entry_with_the_lines_of_a_payment_is_told_whatever_its_key() {
    let money = Money::start().await;
    posted(
        &money,
        &[
            ("lost-1", (WALLET, "7"), (PAYABLES, "9")),
            ("lost-2", (WALLET, "7"), ("FEE_REVENUE", "")),
            ("refund:1:1", (PAYABLES, "9"), (WALLET, "7")),
            (
                "payout:1",
                (PAYABLES, "9"),
                ("BANK_TRANSFER_CLEARING", "payout:1"),
            ),
            ("topped-up", ("BANK", ""), (WALLET, "7")),
            ("taken-out", (WALLET, "7"), ("BANK", "")),
            ("payment-7-decrease-again", (WALLET, "7"), ("BANK", "")),
        ],
    )
    .await;
    closed(&money).await;

    let answer = page(&money, 100, None, None).await;
    assert_eq!(keys(&answer), ["lost-1", "lost-2"]);
    assert_eq!(counts(&answer), [7, 7, 2, 0]);
}

#[tokio::test]
async fn a_key_of_a_payment_is_told_without_the_lines_of_another_flow() {
    let money = Money::start().await;
    let member = "70000001";
    posted(
        &money,
        &[
            ("payment-1-decrease", ("BANK", ""), (WALLET, member)),
            ("payment-2-decrease", (PAYABLES, "9"), (WALLET, member)),
        ],
    )
    .await;
    closed(&money).await;

    let answer = page(&money, 100, None, None).await;
    assert_eq!(keys(&answer), ["payment-1-decrease", "payment-2-decrease"]);
    assert_eq!(answer["entries"][0]["lines"], json!([]));
    assert_eq!(answer["entries"][0]["lineCount"], 2);
    assert_eq!(
        answer["entries"][1]["lines"].as_array().unwrap().len(),
        2,
        "{answer}"
    );
}

#[tokio::test]
async fn a_captured_hold_and_a_linked_adjustment_are_of_another_flow_until_the_link_is_broken() {
    let money = Money::start().await;
    let (payer, merchant) = (money.member_with_balance(1_000).await, new_member());
    let hold = json!({
        "holdKey": "held-1",
        "accountType": WALLET,
        "accountOwner": payer,
        "amount": PRICE,
        "expiresInSeconds": 600,
        "counterLines": [
            {"accountType": PAYABLES, "accountOwner": merchant, "amount": 270},
            {"accountType": "FEE_REVENUE", "amount": 30}
        ]
    });
    done(&money, CALLER, "/ledger/holds", &hold).await;
    done(&money, CALLER, "/ledger/holds/held-1/capture", &json!({})).await;
    let adjusted = done(
        &money,
        CALLER,
        "/ledger/adjustment-requests",
        &json!({
            "requestId": new_request_id(),
            "lines": [
                {"accountType": WALLET, "accountOwner": payer, "amount": 100},
                {"accountType": PAYABLES, "accountOwner": merchant, "amount": -100},
            ],
            "incident": "INC-8",
            "reasonCode": "SYSTEM_FAULT",
            "reason": "The merchant credit was missing",
            "reference": "ticket 8",
        }),
    )
    .await;
    let adjustment = text(&adjusted, "entryKey");
    closed(&money).await;

    let linked = page(&money, 100, None, None).await;
    assert_eq!(keys(&linked), Vec::<String>::new());
    let [read, counted, of_payments, of_another_flow] = counts(&linked);
    assert_eq!((of_payments, of_another_flow), (0, 2), "{linked}");
    assert_eq!(read, counted);
    assert!(!linked.to_string().contains(&merchant), "{linked}");

    for (breaks, mends, bound, told) in [
        (
            "UPDATE ledger_command SET result = 'RELEASED' WHERE scope = 'HOLD_END' AND business_id = $1",
            "UPDATE ledger_command SET result = 'CAPTURED' WHERE scope = 'HOLD_END' AND business_id = $1",
            "held-1",
            "hold:held-1",
        ),
        (
            "UPDATE ledger_command SET entry_keys = ARRAY[NULL]::text[] WHERE scope = 'HOLD_END' AND business_id = $1",
            "UPDATE ledger_command SET entry_keys = ARRAY['hold:' || business_id] WHERE scope = 'HOLD_END' AND business_id = $1",
            "held-1",
            "hold:held-1",
        ),
        (
            "UPDATE ledger_command SET operation = 'HOLD_RELEASE' WHERE scope = 'HOLD_END' AND business_id = $1",
            "UPDATE ledger_command SET operation = 'HOLD_CAPTURE' WHERE scope = 'HOLD_END' AND business_id = $1",
            "held-1",
            "hold:held-1",
        ),
        (
            "UPDATE ledger_hold SET status = 'RELEASED' WHERE hold_key = $1",
            "UPDATE ledger_hold SET status = 'CAPTURED' WHERE hold_key = $1",
            "held-1",
            "hold:held-1",
        ),
        (
            "UPDATE ledger_hold SET entry_key = 'hold:another' WHERE hold_key = $1",
            "UPDATE ledger_hold SET entry_key = 'hold:' || hold_key WHERE hold_key = $1",
            "held-1",
            "hold:held-1",
        ),
        (
            "UPDATE ledger_command SET operation = 'PAYMENT' WHERE scope = 'ADJUSTMENT' AND business_id = $1",
            "UPDATE ledger_command SET operation = 'ADJUSTMENT' WHERE scope = 'ADJUSTMENT' AND business_id = $1",
            adjustment.as_str(),
            adjustment.as_str(),
        ),
        (
            "UPDATE ledger_command SET result = 'REFUSED' WHERE scope = 'ADJUSTMENT' AND business_id = $1",
            "UPDATE ledger_command SET result = 'RECORDED' WHERE scope = 'ADJUSTMENT' AND business_id = $1",
            adjustment.as_str(),
            adjustment.as_str(),
        ),
        (
            "UPDATE ledger_command SET entry_keys = '{}' WHERE scope = 'ADJUSTMENT' AND business_id = $1",
            "UPDATE ledger_command SET entry_keys = ARRAY[business_id] WHERE scope = 'ADJUSTMENT' AND business_id = $1",
            adjustment.as_str(),
            adjustment.as_str(),
        ),
        (
            "DELETE FROM ledger_command WHERE scope = 'ADJUSTMENT' AND business_id = $1",
            "",
            adjustment.as_str(),
            adjustment.as_str(),
        ),
    ] {
        owner_runs(&money, breaks, bound).await;
        let broken = page(&money, 100, None, None).await;
        assert_eq!(keys(&broken), [told], "{breaks}");
        assert_eq!(counts(&broken)[2..], [1, 1], "{breaks}");
        if !mends.is_empty() {
            owner_runs(&money, mends, bound).await;
        }
    }
}

fn refund(payment: &str, number: &str, after_payout: bool, fee: i64) -> PaymentRefund {
    PaymentRefund {
        payment_id: payment.to_owned(),
        refund_id: number.to_owned(),
        debit_request_id: format!("payment-{payment}-decrease"),
        payer_id: "7".to_owned(),
        merchant_id: "9".to_owned(),
        amount: PRICE,
        fee,
        after_payout,
    }
}

async fn journaled(money: &Money, entries: &[Entry]) {
    let mut together = opened(money).await;
    for entry in entries {
        sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
            .bind(entry.key())
            .execute(&mut *together)
            .await
            .unwrap();
        for line in entry.lines() {
            sqlx::query(
                "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ($1, $2, $3, $4)",
            )
            .bind(entry.key())
            .bind(line.account.kind.name())
            .bind(&line.account.owner)
            .bind(line.amount)
            .execute(&mut *together)
            .await
            .unwrap();
        }
    }
    together.commit().await.unwrap();
}

#[tokio::test]
async fn a_refund_is_told_beside_the_payments_with_its_lines() {
    let money = Money::start().await;
    let payer = money.member_with_balance(5_000).await;
    let merchant = new_member();
    paid(&money, "payment-1-decrease", &payer, &merchant, 9).await;
    closed(&money).await;
    let from = walked(&money, 100, None).await.until;

    let refunded = json!({
        "paymentId": "1",
        "refundId": "4",
        "debitRequestId": "payment-1-decrease",
        "payerId": payer,
        "merchantId": merchant,
        "amount": 100,
        "fee": 3,
        "afterPayout": false,
    });
    done(&money, CALLER, "/ledger/refund-decisions", &refunded).await;
    paid(&money, "payment-2-decrease", &payer, &merchant, 0).await;
    closed(&money).await;

    let answer = page(&money, 100, Some(&from), None).await;
    assert_eq!(counts(&answer), [2, 2, 1, 0], "{answer}");
    assert_eq!(keys(&answer), ["payment-2-decrease"]);
    assert_eq!(refund_keys(&answer), ["refund:1:4"]);
    let told = &answer["refundEntries"][0];
    assert_eq!(
        told["postingXid"],
        transaction_of(&money, "refund:1:4").await.to_string()
    );
    assert!(told["recordedAt"].is_string());
    assert_eq!(told["lineCount"], 3);
    assert_eq!(
        told["lines"],
        json!([
            {"accountType": PAYABLES, "accountOwner": merchant, "currency": "KRW", "amount": 97},
            {"accountType": "FEE_REVENUE", "accountOwner": "", "currency": "KRW", "amount": 3},
            {"accountType": WALLET, "accountOwner": payer, "currency": "KRW", "amount": -100},
        ])
    );
}

#[tokio::test]
async fn a_debit_of_a_payment_that_was_taken_back_whole_is_told_among_the_refunds() {
    let money = Money::start().await;
    let payer = money.member_with_balance(5_000).await;
    paid(&money, "payment-1-decrease", &payer, &new_member(), 9).await;
    let taken_back = new_request_id();
    let body = json!({"requestId": taken_back, "refundedRequestId": "payment-1-decrease"});
    done(&money, "remittance-service", "/money/refund", &body).await;
    closed(&money).await;

    let answer = page(&money, 100, None, None).await;
    assert_eq!(keys(&answer), ["payment-1-decrease"]);
    assert_eq!(refund_keys(&answer), [taken_back]);
    assert_eq!(answer["refundEntries"][0]["lineCount"], 3);
}

#[tokio::test]
async fn an_entry_is_told_among_the_refunds_by_its_key_or_by_its_lines() {
    let money = Money::start().await;
    posted(
        &money,
        &[
            ("a-1", (PAYABLES, "9"), (WALLET, "7")),
            ("a-2", (RECEIVABLES, "9"), (WALLET, "7")),
            ("a-3", ("FEE_REVENUE", ""), (WALLET, "7")),
            ("b-1", ("BANK", ""), (WALLET, "7")),
            ("b-2", (WALLET, "8"), (WALLET, "7")),
            ("b-3", (WALLET, "7"), (RECEIVABLES, "9")),
            ("refund:1:1", ("BANK", ""), (WALLET, "70000001")),
            ("refund:1:2", (WALLET, "7"), (PAYABLES, "9")),
            ("refund:1:", ("BANK", ""), (WALLET, "7")),
            ("refund:1:2:3", ("BANK", ""), (WALLET, "7")),
            ("xrefund:1:2", ("BANK", ""), (WALLET, "7")),
            ("payment-1-decrease", (PAYABLES, "9"), (WALLET, "7")),
        ],
    )
    .await;
    let line = |account, amount| Line { account, amount };
    journaled(
        &money,
        &[
            Entry::found(
                "c-1",
                vec![
                    line(Account::wallet("7"), 200),
                    line(Account::merchant_payables("9"), 100),
                    line(Account::bank(), -300),
                ],
            )
            .unwrap(),
            Entry::found(
                "c-2",
                vec![
                    line(Account::bank(), 300),
                    line(Account::wallet("7"), -200),
                    line(Account::merchant_payables("9"), -100),
                ],
            )
            .unwrap(),
        ],
    )
    .await;
    closed(&money).await;

    let answer = page(&money, 100, None, None).await;
    assert_eq!(refund_keys(&answer), ["a-1", "a-2", "a-3", "refund:1:1"]);
    assert_eq!(keys(&answer), ["payment-1-decrease", "refund:1:2"]);
    assert_eq!(counts(&answer), [14, 14, 2, 0]);
    let refunds = answer["refundEntries"].as_array().unwrap();
    assert_eq!(refunds[1]["lines"].as_array().unwrap().len(), 2);
    assert_eq!(refunds[3]["lines"], json!([]));
    assert!(!answer.to_string().contains("70000001"), "{answer}");
}

#[tokio::test]
async fn an_adjustment_that_gives_back_is_of_another_flow_until_its_link_is_broken() {
    let money = Money::start().await;
    let (payer, merchant) = (money.member_with_balance(1_000).await, new_member());
    paid(&money, "payment-1-decrease", &payer, &merchant, 0).await;
    let adjusted = done(
        &money,
        CALLER,
        "/ledger/adjustment-requests",
        &json!({
            "requestId": new_request_id(),
            "lines": [
                {"accountType": PAYABLES, "accountOwner": merchant, "amount": 100},
                {"accountType": WALLET, "accountOwner": payer, "amount": -100},
            ],
            "incident": "INC-8",
            "reasonCode": "SYSTEM_FAULT",
            "reason": "The payer paid too much",
            "reference": "ticket 8",
        }),
    )
    .await;
    let adjustment = text(&adjusted, "entryKey");
    closed(&money).await;

    let linked = page(&money, 100, None, None).await;
    assert_eq!(refund_keys(&linked), Vec::<String>::new());
    assert_eq!(counts(&linked)[2..], [1, 1], "{linked}");

    owner_runs(
        &money,
        "UPDATE ledger_command SET result = 'REFUSED' WHERE scope = 'ADJUSTMENT' AND business_id = $1",
        &adjustment,
    )
    .await;
    let broken = page(&money, 100, None, None).await;
    assert_eq!(refund_keys(&broken), [adjustment]);
    assert_eq!(counts(&broken)[2..], [1, 0], "{broken}");
}

#[tokio::test]
async fn every_entry_the_ledger_can_write_is_told_as_what_it_is() {
    let money = Money::start().await;
    let payee = Payee {
        merchant_id: "9".to_owned(),
        fee: 30,
    };
    let payout = Entry::payout("1", "9", PRICE, 10);
    let payment = Entry::payment("payment-1-decrease", "7", PRICE, &payee);
    let refunds = [
        Entry::refund(&refund("1", "1", false, 30)),
        Entry::refund(&refund("1", "2", true, 30)),
        Entry::refund(&refund("1", "3", true, 0)),
        Entry::refund(&refund("1", "4", false, PRICE)),
        payment.reversed_as("reversed-payment"),
    ];
    let others = [
        Entry::bank_to_wallet("bank-to-wallet", "7", PRICE),
        Entry::recharge_held("held", PRICE),
        Entry::recharge_held_by_the_release_before("held-before", PRICE),
        Entry::recharge_released("held", PRICE),
        Entry::recharge_released_by_the_release_before("held-before", PRICE),
        Entry::direct_top_up("top-up", "7", PRICE),
        Entry::wallet_to_bank("wallet-to-bank", "7", PRICE),
        Entry::wallet_to_bank_transfer("transfer", "7", PRICE),
        Entry::wallet_to_bank("returned", "7", PRICE).reversed_as("reversed-debit"),
        Entry::wallet_to_bank_transfer("returned", "7", PRICE).reversed_as("reversed-transfer"),
        payout.confirmed_by_the_bank().unwrap(),
        payout,
        Entry::paid_ahead_of_bank("ahead", "transfer", "7", PRICE),
        Entry::paid_twice("1", "transfer", PRICE),
        Entry::recovered("transfer", PRICE),
        Entry::not_paid_by_the_bank("transfer", PRICE),
        Entry::capture_of_a_hold(
            "between-wallets",
            &Account::wallet("7"),
            PRICE,
            &[Line {
                account: Account::wallet("8"),
                amount: PRICE,
            }],
        )
        .unwrap(),
    ];
    journaled(&money, std::slice::from_ref(&payment)).await;
    journaled(&money, &refunds).await;
    journaled(&money, &others).await;
    closed(&money).await;

    let answer = page(&money, 100, None, None).await;
    let mut expected: Vec<_> = refunds.iter().map(Entry::key).collect();
    expected.sort_unstable();
    assert_eq!(keys(&answer), [payment.key()]);
    assert_eq!(refund_keys(&answer), expected);
    assert_eq!(counts(&answer), [23, 23, 1, 0]);
    assert_eq!(
        payout_entries(&answer),
        of_payment_1(&[
            "confirmed:payout:1",
            "confirmed:payout:1:again:transfer",
            "payout:1"
        ])
    );
}

fn payout_entries(answer: &Value) -> Vec<(String, Option<String>)> {
    let mut told: Vec<_> = answer["payoutEntries"]
        .as_array()
        .unwrap_or_else(|| panic!("payoutEntries of {answer}"))
        .iter()
        .map(|entry| {
            (
                text(entry, "entryKey"),
                entry["paymentId"].as_str().map(str::to_owned),
            )
        })
        .collect();
    told.sort();
    told
}

fn of_payment_1(keys: &[&str]) -> Vec<(String, Option<String>)> {
    keys.iter()
        .map(|key| ((*key).to_owned(), Some("1".to_owned())))
        .collect()
}

fn without_the_payouts(answer: &Value) -> Value {
    let mut before = answer.clone();
    before
        .as_object_mut()
        .unwrap()
        .remove("payoutEntries")
        .unwrap_or_else(|| panic!("payoutEntries of {answer}"));
    before
}

async fn returned_by_the_bank(money: &Money, payment: &str) {
    let mut together = opened(money).await;
    let returned = format!("returned:payout:{payment}");
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
        .bind(&returned)
        .execute(&mut *together)
        .await
        .unwrap();
    let copied = sqlx::query(
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         SELECT $1, account_type, account_owner, -amount FROM ledger_line WHERE entry_key = $2 \
         ORDER BY line_id",
    )
    .bind(&returned)
    .bind(format!("confirmed:payout:{payment}"))
    .execute(&mut *together)
    .await
    .unwrap();
    assert_eq!(copied.rows_affected(), 2);
    together.commit().await.unwrap();
}

#[tokio::test]
async fn the_entries_of_a_payout_are_told_with_their_payment_and_change_nothing_else_of_the_page() {
    let money = Money::start().await;
    let payer = money.member_with_balance(5_000).await;
    let merchant = new_member();
    paid(&money, "payment-1-decrease", &payer, &merchant, 9).await;
    closed(&money).await;
    let from = walked(&money, 100, None).await.until;
    let before = page(&money, 100, Some(&from), None).await;
    assert_eq!(counts(&before), [0, 0, 0, 0], "{before}");

    let sent = PRICE - 9;
    let payout = json!({
        "paymentId": "1", "debitRequestId": "payment-1-decrease", "merchantId": merchant,
        "amount": sent, "fee": 9, "offset": 0,
    });
    done(&money, CALLER, "/ledger/payouts", &payout).await;
    done(
        &money,
        CALLER,
        "/ledger/payouts/confirm",
        &json!({"paymentId": "1"}),
    )
    .await;
    for transfer in ["second-transfer", "third-transfer"] {
        let twice = json!({"requestId": transfer, "paymentId": "1", "merchantId": merchant, "amount": sent});
        let (status, claimed) = money
            .post_json("/ledger/bank-claims/paid-twice", &twice.to_string())
            .await;
        assert_eq!(status, StatusCode::OK, "{claimed}");
    }
    let recovery = json!({
        "requestId": "second-transfer", "staff": "operator-kim",
        "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
        "reason": "The merchant sent the second payout back", "reference": "BANK-STATEMENT-1209",
    });
    let (status, recovered) = money
        .post_json("/ledger/bank-claims/recover", &recovery.to_string())
        .await;
    assert_eq!(status, StatusCode::OK, "{recovered}");
    returned_by_the_bank(&money, "1").await;
    closed(&money).await;

    let answer = page(&money, 100, Some(&from), None).await;

    assert_eq!(
        payout_entries(&answer),
        of_payment_1(&[
            "confirmed:payout:1",
            "confirmed:payout:1:again:second-transfer",
            "confirmed:payout:1:again:third-transfer",
            "payout:1",
            "recovered:second-transfer",
            "returned:payout:1",
        ])
    );
    let told = answer["payoutEntries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["entryKey"] == "payout:1")
        .unwrap();
    assert_eq!(
        told["postingXid"],
        transaction_of(&money, "payout:1").await.to_string()
    );
    assert!(told["recordedAt"].is_string());
    assert_eq!(
        told["lines"][0],
        json!({"accountType": PAYABLES, "accountOwner": merchant, "currency": "KRW", "amount": sent})
    );
    assert_eq!(payout_entries(&before), []);
    let mut expected = without_the_payouts(&before);
    for field in ["read", "counted"] {
        expected[field] = json!(6);
    }
    for field in ["until", "watermark"] {
        expected[field] = answer[field].clone();
    }
    assert_eq!(without_the_payouts(&answer), expected);
    assert_eq!(keys(&answer), Vec::<String>::new());
    assert_eq!(refund_keys(&answer), Vec::<String>::new());
    assert_eq!(counts(&answer), [6, 6, 0, 0]);
}

#[tokio::test]
async fn a_key_that_begins_as_one_of_a_payout_and_names_no_payment_is_told_without_one() {
    let money = Money::start().await;
    let clearing = ("BANK_TRANSFER_CLEARING", "payout:1");
    let ahead = ("PAID_AHEAD_OF_BANK", "refund-ahead");
    let unread = [
        "confirmed:payout:1:again:",
        "confirmed:payout:1:again:two words",
        "confirmed:payout:x",
        "payout:",
        "payout:007",
        "payout:1:again:transfer",
        "payout:seven",
        "returned:payout:1:again:transfer",
        "returned:payout:1x",
    ];
    let of_other_flows = [
        "confirmed:remittance-1-decrease",
        "not-paid:refund-ahead",
        "recovered:nobody-claimed",
        "recovered:refund-ahead",
        "xpayout:1",
    ];
    let mut entries: Vec<_> = unread
        .iter()
        .chain(&of_other_flows)
        .map(|key| (*key, (PAYABLES, "9"), clearing))
        .collect();
    entries.push(("payout:0", (PAYABLES, "9"), clearing));
    entries.push(("payout:1", (WALLET, "7"), (PAYABLES, "9")));
    entries.push(("payout:2", (PAYABLES, "9"), (WALLET, "7")));
    entries.push(("recovered:claimed-without-a-payment", ("BANK", ""), ahead));
    posted(&money, &entries).await;
    for (request, kind, payment) in [
        ("refund-ahead", "REFUND_AHEAD_OF_BANK", None),
        (
            "claimed-without-a-payment",
            "PAYOUT_PAID_TWICE",
            None::<&str>,
        ),
    ] {
        sqlx::query(
            "INSERT INTO bank_claim (debit_request_id, amount, status, kind, payment_id) \
             VALUES ($1, 300, 'RECOVERED', $2, $3)",
        )
        .bind(request)
        .bind(kind)
        .bind(payment)
        .execute(money.owner.pool())
        .await
        .unwrap();
    }
    closed(&money).await;

    let answer = page(&money, 100, None, None).await;

    let mut expected: Vec<(String, Option<String>)> =
        unread.iter().map(|key| ((*key).to_owned(), None)).collect();
    expected.push(("payout:0".to_owned(), Some("0".to_owned())));
    expected.push(("payout:1".to_owned(), Some("1".to_owned())));
    expected.push(("payout:2".to_owned(), Some("2".to_owned())));
    expected.push(("recovered:claimed-without-a-payment".to_owned(), None));
    expected.sort();
    assert_eq!(payout_entries(&answer), expected);
    assert_eq!(keys(&answer), ["payout:1"]);
    assert_eq!(refund_keys(&answer), ["payout:2"]);
    assert_eq!(counts(&answer), [18, 18, 1, 0]);
}

#[tokio::test]
async fn pages_tell_each_entry_of_a_payout_once_whatever_their_size() {
    let money = Money::start().await;
    let entries: Vec<String> = (1..=7)
        .flat_map(|payment| {
            [
                format!("payout:{payment}"),
                format!("confirmed:payout:{payment}"),
            ]
        })
        .collect();
    let posted_together: Vec<_> = entries
        .iter()
        .map(|key| (key.as_str(), (PAYABLES, "9"), ("BANK", "")))
        .collect();
    posted(&money, &posted_together[..5]).await;
    posted(&money, &posted_together[5..]).await;
    closed(&money).await;
    let mut expected = entries.clone();
    expected.sort();

    for size in [1, 2, 3, 5, 14, 100] {
        let (mut after, mut until, mut told) = (None::<String>, None::<String>, Vec::new());
        loop {
            let answer = page(&money, size, after.as_deref(), until.as_deref()).await;
            let of_the_page = payout_entries(&answer);
            assert!(of_the_page.len() <= size, "{answer}");
            told.extend(of_the_page.into_iter().map(|(key, _)| key));
            until = Some(text(&answer, "until"));
            match answer["next"].as_str() {
                Some(next) => after = Some(next.to_owned()),
                None => break,
            }
        }
        told.sort();
        assert_eq!(told, expected, "pages of {size}");
    }
}

#[tokio::test]
async fn pages_of_refunds_and_payments_tell_each_once_whatever_their_size() {
    let money = Money::start().await;
    let refunds = ["refund:1:1", "refund:1:2", "refund:2:1"];
    posted(
        &money,
        &refunds.map(|key| (key, (PAYABLES, "9"), (WALLET, "7"))),
    )
    .await;
    posted(
        &money,
        &[
            ("payment-3-decrease", (WALLET, "7"), (PAYABLES, "9")),
            ("refund:3:1", (RECEIVABLES, "9"), (WALLET, "7")),
        ],
    )
    .await;
    closed(&money).await;

    let first = page(&money, 2, None, None).await;
    assert_eq!(keys(&first), Vec::<String>::new());
    assert_eq!(refund_keys(&first), refunds[..2]);
    assert!(first["next"].is_string());
    for size in [1, 2, 3, 5, 100] {
        let walk = walked(&money, size, None).await;
        assert_eq!(walk.keys, ["payment-3-decrease"], "{size}");
        assert_eq!(
            walk.refund_keys,
            [refunds.as_slice(), &["refund:3:1"]].concat(),
            "{size}"
        );
        assert_eq!(walk.read, 5, "{size}");
    }
}

#[tokio::test]
async fn a_ledger_that_went_back_refuses_the_place_instead_of_answering_an_empty_page() {
    let money = Money::start().await;
    paid_in_the_journal(&money, &["payment-1-decrease"]).await;
    closed(&money).await;
    let now = number(&page(&money, 10, None, None).await, "watermark");
    let ahead = now + 1_000_000;

    for query in [
        format!("?after={ahead}"),
        format!("?after={ahead}.61"),
        format!("?after={ahead}&until={ahead}"),
        format!("?until={ahead}"),
        format!("?after=1&until={}", u64::MAX),
    ] {
        let (status, refused) = asked(&money, CALLER, &query).await;
        assert_eq!(status, StatusCode::CONFLICT, "{query} {refused}");
        assert_eq!(refused["error"], "LEDGER_WENT_BACK", "{query}");
    }
}

#[tokio::test]
async fn a_ledger_copied_into_a_server_with_new_transaction_ids_is_refused_also_from_the_start() {
    let money = Money::start().await;
    paid_in_the_journal(&money, &["payment-1-decrease"]).await;
    paid_in_the_journal(&money, &["payment-2-decrease"]).await;
    closed(&money).await;
    owner_runs(
        &money,
        "UPDATE ledger_entry SET posting_xid = '900000000'::xid8 WHERE entry_key = $1",
        "payment-1-decrease",
    )
    .await;

    for query in ["", "?after=3"] {
        let (status, refused) = asked(&money, CALLER, query).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "LEDGER_WENT_BACK");
    }
}

#[tokio::test]
async fn entries_from_before_the_transaction_id_are_left_out_and_the_page_says_so() {
    let money = Money::start().await;
    paid_in_the_journal(&money, &["payment-1-decrease"]).await;
    paid_in_the_journal(&money, &["payment-2-decrease"]).await;
    closed(&money).await;
    money
        .execute(
            "ALTER TABLE ledger_entry DROP CONSTRAINT ledger_entry_posted_under_a_transaction_id; \
             UPDATE ledger_entry SET posting_xid = NULL WHERE entry_key = 'payment-1-decrease'; \
             ALTER TABLE ledger_entry ADD CONSTRAINT ledger_entry_posted_under_a_transaction_id \
               CHECK (posting_xid IS NOT NULL) NOT VALID",
        )
        .await;

    let answer = page(&money, 100, None, None).await;
    assert_eq!(keys(&answer), ["payment-2-decrease"]);
    assert_eq!(counts(&answer), [1, 1, 1, 0]);
    assert_eq!(answer["entriesWithoutATransactionId"], true);
}

#[tokio::test]
async fn an_empty_journal_answers_a_bound_to_go_on_from() {
    let money = Money::start().await;
    let answer = page(&money, 10, None, None).await;
    assert_eq!(counts(&answer), [0; 4]);
    assert_eq!(answer["next"], Value::Null);
    assert_eq!(answer["entriesWithoutATransactionId"], false);
    assert!(number(&answer, "until") > 0);
}

#[tokio::test]
async fn an_entry_shows_a_bounded_number_of_its_lines() {
    let money = Money::start().await;
    paid_in_the_journal(&money, &["payment-1-decrease"]).await;
    owner_runs(
        &money,
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         SELECT $1, 'BANK', '', CASE WHEN n % 2 = 0 THEN 1 ELSE -1 END FROM generate_series(1, 1000) n",
        "payment-1-decrease",
    )
    .await;
    closed(&money).await;

    let answer = page(&money, 10, None, None).await;
    let entry = &answer["entries"][0];
    assert_eq!(entry["lineCount"], 1_002);
    assert_eq!(entry["lines"].as_array().unwrap().len(), 4);
}

#[tokio::test]
async fn only_the_service_of_the_payments_may_walk_and_only_from_a_place_it_was_told() {
    let money = Money::start().await;
    for caller in ["wallet-service", "remittance-service", "money-service"] {
        let (status, refused) = asked(&money, caller, "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "PAYMENTS_NOT_FOR_THIS_SERVICE");
    }
    let (status, refused) = money.get(PATH).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "SERVICE_NOT_NAMED");
    let too_long = "61".repeat(256);
    for query in [
        "?size=0",
        "?size=1001",
        "?size=ten",
        "?size=1&size=1",
        "?after=",
        "?after=abc",
        "?after=-1",
        "?after=%2B5",
        "?after=007",
        "?after=18446744073709551616",
        "?after=5.",
        "?after=5.6",
        "?after=5.6A",
        "?after=5.00",
        "?after=5.ff",
        "?after=.61",
        "?after=5&after=5",
        &format!("?after=5.{too_long}"),
        "?until=",
        "?until=5.61",
        "?until=05",
        "?until=5&until=5",
        "?after=6&until=5",
        "?after=5.61&until=5",
        "?untill=5",
        "?afterXid=5",
    ] {
        let (status, refused) = asked(&money, CALLER, query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query} {refused}");
        assert_eq!(refused["error"], "INVALID_PAGE", "{query}");
    }
    assert_eq!(
        counts(&page(&money, 1_000, Some("5"), Some("5")).await),
        [0; 4]
    );
}
