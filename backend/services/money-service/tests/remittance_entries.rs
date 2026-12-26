mod support;

use std::collections::{BTreeMap, BTreeSet};

use money_service::adapter::{
    new_remittance_entries::{COUNTED_BETWEEN, WALKED_AMONG},
    remittance_entries::{
        CLAIMS_KEPT, COUNTED_AFTER as OLD_ENTRIES_COUNTED_AFTER,
        ENTRIES_AFTER as OLD_ENTRIES_AFTER, ENTRIES_KEPT, REFUNDS_KEPT,
    },
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgConnection};
use support::{Money, new_member, new_request_id};

const CALLER: &str = "remittance-service";
const NEW_ENTRIES: &str = "/ledger/new-remittance-entries";
const BY_ID: &str = "/ledger/remittance-entries-by-id";
const OLD_ENTRIES: &str = "/ledger/remittance-entries";
const AMOUNT: i64 = 24_000;
const BANK: (&str, &str) = ("BANK", "");

fn debit_of(id: &str) -> String {
    format!("remittance-{id}-decrease")
}

fn credit_of(id: &str) -> String {
    format!("remittance-{id}-increase")
}

fn refund_of(id: &str) -> String {
    format!("remittance-{id}-refund")
}

async fn done(money: &Money, path: &str, body: Value) -> Value {
    let (status, answer) = money.post_json(path, &body.to_string()).await;
    assert_eq!(status, StatusCode::OK, "{path} {answer}");
    answer
}

async fn debited(money: &Money, sender: &str, to_a_bank_account: bool) -> String {
    let id = new_request_id();
    let mut body =
        json!({"requestId": debit_of(&id), "targetMembershipId": sender, "amount": AMOUNT});
    if to_a_bank_account {
        body["bankTransfer"] = json!(true);
    }
    let answer = done(money, "/money/decrease", body).await;
    assert_eq!(answer["moneyChangingResultStatus"], 1, "{answer}");
    id
}

async fn refunded(money: &Money, request_id: &str, id: &str, ahead_of_bank: bool) {
    let mut body = json!({"requestId": request_id, "refundedRequestId": debit_of(id)});
    if ahead_of_bank {
        body["aheadOfBank"] = json!(true);
    }
    done(money, "/money/refund", body).await;
}

async fn answered_by_the_bank(money: &Money, id: &str, bank_paid: bool) {
    done(
        money,
        "/ledger/bank-claims/answer",
        json!({"requestId": debit_of(id), "bankPaid": bank_paid}),
    )
    .await;
}

struct Remittances {
    sender: String,
    receiver: String,
    credited: String,
    refunded: String,
    confirmed: String,
    refunded_before_the_bank: String,
    not_paid: String,
    recovered: String,
    claimed: String,
    refunded_by_another: (String, String),
    sent_and_refunded_by_another: (String, String),
}

async fn a_remittance_of_every_path(money: &Money) -> Remittances {
    let sender = money.member_with_balance(1_000_000).await;
    let receiver = money.member_with_balance(0).await;

    let credited = debited(money, &sender, false).await;
    money
        .applied("/money/increase", &credit_of(&credited), &receiver, AMOUNT)
        .await;

    let refunded_id = debited(money, &sender, false).await;
    refunded(money, &refund_of(&refunded_id), &refunded_id, false).await;

    let confirmed = debited(money, &sender, true).await;
    done(
        money,
        "/ledger/transfers/confirm",
        json!({"requestId": debit_of(&confirmed)}),
    )
    .await;

    let refunded_before_the_bank = debited(money, &sender, true).await;
    refunded(
        money,
        &refund_of(&refunded_before_the_bank),
        &refunded_before_the_bank,
        false,
    )
    .await;

    let not_paid = debited(money, &sender, true).await;
    refunded(money, &refund_of(&not_paid), &not_paid, true).await;
    answered_by_the_bank(money, &not_paid, false).await;

    let recovered = debited(money, &sender, true).await;
    refunded(money, &refund_of(&recovered), &recovered, true).await;
    answered_by_the_bank(money, &recovered, true).await;
    done(
        money,
        "/ledger/bank-claims/recover",
        json!({
            "requestId": debit_of(&recovered),
            "staff": "operator-kim",
            "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
            "reason": "The receiver sent the transfer back",
            "reference": "BANK-STATEMENT-1226"
        }),
    )
    .await;

    let claimed = debited(money, &sender, true).await;
    refunded(money, &refund_of(&claimed), &claimed, true).await;

    let refunded_by_another = (debited(money, &sender, false).await, new_request_id());
    refunded(money, &refunded_by_another.1, &refunded_by_another.0, false).await;

    let sent_and_refunded_by_another = (debited(money, &sender, true).await, new_request_id());
    refunded(
        money,
        &sent_and_refunded_by_another.1,
        &sent_and_refunded_by_another.0,
        false,
    )
    .await;

    Remittances {
        sender,
        receiver,
        credited,
        refunded: refunded_id,
        confirmed,
        refunded_before_the_bank,
        not_paid,
        recovered,
        claimed,
        refunded_by_another,
        sent_and_refunded_by_another,
    }
}

impl Remittances {
    fn entries(&self) -> BTreeSet<(String, String)> {
        let of = |id: &String, keys: Vec<String>| {
            keys.into_iter()
                .map(|key| (id.clone(), key))
                .collect::<Vec<_>>()
        };
        let confirmed = |id: &str| format!("confirmed:{}", debit_of(id));
        [
            of(
                &self.credited,
                vec![debit_of(&self.credited), credit_of(&self.credited)],
            ),
            of(
                &self.refunded,
                vec![debit_of(&self.refunded), refund_of(&self.refunded)],
            ),
            of(
                &self.confirmed,
                vec![debit_of(&self.confirmed), confirmed(&self.confirmed)],
            ),
            of(
                &self.refunded_before_the_bank,
                vec![
                    debit_of(&self.refunded_before_the_bank),
                    refund_of(&self.refunded_before_the_bank),
                ],
            ),
            of(
                &self.not_paid,
                vec![
                    debit_of(&self.not_paid),
                    refund_of(&self.not_paid),
                    format!("not-paid:{}", debit_of(&self.not_paid)),
                ],
            ),
            of(
                &self.recovered,
                vec![
                    debit_of(&self.recovered),
                    refund_of(&self.recovered),
                    confirmed(&self.recovered),
                    format!("recovered:{}", debit_of(&self.recovered)),
                ],
            ),
            of(
                &self.claimed,
                vec![debit_of(&self.claimed), refund_of(&self.claimed)],
            ),
            of(
                &self.refunded_by_another.0,
                vec![
                    debit_of(&self.refunded_by_another.0),
                    self.refunded_by_another.1.clone(),
                ],
            ),
            of(
                &self.sent_and_refunded_by_another.0,
                vec![
                    debit_of(&self.sent_and_refunded_by_another.0),
                    self.sent_and_refunded_by_another.1.clone(),
                ],
            ),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

async fn asked(money: &Money, header: Option<(&str, &str)>, body: &Value) -> (StatusCode, Value) {
    let mut request = money
        .client()
        .post(format!("{}{BY_ID}", money.service))
        .header("content-type", "application/json")
        .body(body.to_string());
    if let Some((name, value)) = header {
        request = request.header(name, value);
    }
    money.send(request).await
}

async fn named(money: &Money, remittances: &[&str]) -> Value {
    let (status, answer) = asked(
        money,
        Some(("x-jaypay-service", CALLER)),
        &json!({"remittances": remittances}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

fn line(account: (&str, &str), amount: i64) -> Value {
    json!({"accountType": account.0, "accountOwner": account.1, "currency": "KRW", "amount": amount})
}

fn entry(role: &str, key: &str, debited: (&str, &str), credited: (&str, &str)) -> Value {
    json!({
        "role": role,
        "key": key,
        "lines": [line(debited, AMOUNT), line(credited, -AMOUNT)],
        "lineCount": 2,
    })
}

fn told(remittance: &Value) -> Vec<Value> {
    remittance["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            let mut entry = entry.clone();
            let recorded_at = entry.as_object_mut().unwrap().remove("recordedAt");
            assert!(recorded_at.is_some_and(|at| at.as_str().is_some_and(|at| at.len() > 10)));
            entry["lines"]
                .as_array_mut()
                .unwrap()
                .sort_by_key(|line| -line["amount"].as_i64().unwrap());
            entry
        })
        .collect()
}

fn claim(status: &str, id: &str) -> Value {
    json!({"status": status, "refundRequestId": refund_of(id), "amount": AMOUNT})
}

#[tokio::test]
async fn every_entry_of_a_remittance_is_told_with_its_role_and_its_lines() {
    let money = Money::start().await;
    let made = a_remittance_of_every_path(&money).await;
    let (sender, receiver) = (
        ("WALLET", made.sender.as_str()),
        ("WALLET", made.receiver.as_str()),
    );
    let ids = [
        &made.credited,
        &made.refunded,
        &made.confirmed,
        &made.refunded_before_the_bank,
        &made.not_paid,
        &made.recovered,
        &made.claimed,
    ];
    let debits: Vec<String> = ids.iter().map(|id| debit_of(id)).collect();
    let refunds: Vec<String> = ids.iter().map(|id| refund_of(id)).collect();
    let waiting: Vec<(&str, &str)> = debits
        .iter()
        .map(|debit| ("BANK_TRANSFER_CLEARING", debit.as_str()))
        .collect();
    let ahead: Vec<(&str, &str)> = debits
        .iter()
        .map(|debit| ("PAID_AHEAD_OF_BANK", debit.as_str()))
        .collect();

    let answer = named(
        &money,
        &ids.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
    )
    .await;
    let remittances = answer["remittances"].as_array().unwrap();
    assert_eq!(remittances.len(), ids.len(), "{answer}");
    for (remittance, id) in remittances.iter().zip(ids) {
        assert_eq!(remittance["id"], id.as_str(), "{answer}");
    }

    assert_eq!(
        told(&remittances[0]),
        [
            entry("DEBIT", &debits[0], sender, BANK),
            entry("CREDIT", &credit_of(&made.credited), BANK, receiver),
        ]
    );
    assert_eq!(
        told(&remittances[1]),
        [
            entry("DEBIT", &debits[1], sender, BANK),
            entry("REFUND", &refunds[1], BANK, sender),
        ]
    );
    assert_eq!(
        told(&remittances[2]),
        [
            entry("DEBIT", &debits[2], sender, waiting[2]),
            entry(
                "CONFIRMED",
                &format!("confirmed:{}", debits[2]),
                waiting[2],
                BANK
            ),
        ]
    );
    assert_eq!(
        told(&remittances[3]),
        [
            entry("DEBIT", &debits[3], sender, waiting[3]),
            entry("REFUND", &refunds[3], waiting[3], sender),
        ]
    );
    assert_eq!(
        told(&remittances[4]),
        [
            entry("DEBIT", &debits[4], sender, waiting[4]),
            entry("REFUND", &refunds[4], ahead[4], sender),
            entry(
                "NOT_PAID",
                &format!("not-paid:{}", debits[4]),
                waiting[4],
                ahead[4]
            ),
        ]
    );
    assert_eq!(
        told(&remittances[5]),
        [
            entry("DEBIT", &debits[5], sender, waiting[5]),
            entry("REFUND", &refunds[5], ahead[5], sender),
            entry(
                "CONFIRMED",
                &format!("confirmed:{}", debits[5]),
                waiting[5],
                BANK
            ),
            entry(
                "RECOVERED",
                &format!("recovered:{}", debits[5]),
                BANK,
                ahead[5]
            ),
        ]
    );
    assert_eq!(
        told(&remittances[6]),
        [
            entry("DEBIT", &debits[6], sender, waiting[6]),
            entry("REFUND", &refunds[6], ahead[6], sender),
        ]
    );
    let claims: Vec<&Value> = remittances
        .iter()
        .map(|remittance| &remittance["bankClaim"])
        .collect();
    assert_eq!(
        claims,
        [
            &Value::Null,
            &Value::Null,
            &Value::Null,
            &Value::Null,
            &claim("SETTLED", &made.not_paid),
            &claim("RECOVERED", &made.recovered),
            &claim("OPEN", &made.claimed),
        ]
    );
    for remittance in remittances {
        assert!(remittance.as_object().unwrap().contains_key("bankClaim"));
    }
    assert!(answer["readAt"].as_str().is_some_and(|at| at.len() > 10));
    assert!(
        answer["watermark"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            > 0
    );
    assert!(
        answer["incarnation"]
            .as_str()
            .is_some_and(|told| told.len() == 36)
    );
}

fn refund_by_another(
    key: &str,
    debited: (&str, &str),
    sender: (&str, &str),
    refunds: &str,
) -> Value {
    let mut entry = entry("REFUND_BY_ANOTHER", key, debited, sender);
    entry["refunds"] = json!(refunds);
    entry
}

#[tokio::test]
async fn the_ledger_finds_the_refund_under_another_request_id_and_tells_each_entry_once() {
    let money = Money::start().await;
    let made = a_remittance_of_every_path(&money).await;
    let sender = ("WALLET", made.sender.as_str());
    let (member, by_another) = &made.refunded_by_another;
    let (sent, by_another_after) = &made.sent_and_refunded_by_another;
    let waiting = debit_of(sent);
    let under_the_key_of_the_credit = debited(&money, &made.sender, false).await;
    refunded(
        &money,
        &credit_of(&under_the_key_of_the_credit),
        &under_the_key_of_the_credit,
        false,
    )
    .await;
    let nothing = new_request_id();

    let answer = named(
        &money,
        &[
            member,
            sent,
            &made.refunded,
            &under_the_key_of_the_credit,
            &made.credited,
            &nothing,
        ],
    )
    .await;
    let remittances = answer["remittances"].as_array().unwrap();

    assert_eq!(
        told(&remittances[0]),
        [
            entry("DEBIT", &debit_of(member), sender, BANK),
            refund_by_another(by_another, BANK, sender, &debit_of(member)),
        ]
    );
    assert_eq!(
        told(&remittances[1]),
        [
            entry(
                "DEBIT",
                &waiting,
                sender,
                ("BANK_TRANSFER_CLEARING", &waiting)
            ),
            refund_by_another(
                by_another_after,
                ("BANK_TRANSFER_CLEARING", &waiting),
                sender,
                &waiting
            ),
        ]
    );
    assert_eq!(
        told(&remittances[2]),
        [
            entry("DEBIT", &debit_of(&made.refunded), sender, BANK),
            entry("REFUND", &refund_of(&made.refunded), BANK, sender),
        ]
    );
    assert_eq!(
        told(&remittances[3]),
        [
            entry(
                "DEBIT",
                &debit_of(&under_the_key_of_the_credit),
                sender,
                BANK
            ),
            entry(
                "CREDIT",
                &credit_of(&under_the_key_of_the_credit),
                BANK,
                sender
            ),
        ]
    );
    assert_eq!(told(&remittances[4]).len(), 2, "{answer}");
    assert_eq!(told(&remittances[5]), Vec::<Value>::new(), "{answer}");
}

#[tokio::test]
async fn a_completed_remittance_refunded_under_another_request_id_tells_the_refund_by_another() {
    let money = Money::start().await;
    let sender = money.member_with_balance(100_000).await;
    let receiver = money.member_with_balance(0).await;
    let completed = debited(&money, &sender, false).await;
    money
        .applied("/money/increase", &credit_of(&completed), &receiver, AMOUNT)
        .await;
    let by_another = new_request_id();
    refunded(&money, &by_another, &completed, false).await;
    let (sender, receiver) = (("WALLET", sender.as_str()), ("WALLET", receiver.as_str()));

    let answer = named(&money, &[&completed]).await;

    assert_eq!(
        told(&answer["remittances"][0]),
        [
            entry("DEBIT", &debit_of(&completed), sender, BANK),
            entry("CREDIT", &credit_of(&completed), BANK, receiver),
            refund_by_another(&by_another, BANK, sender, &debit_of(&completed)),
        ]
    );
}

async fn journal(money: &Money, key: &str, debited: (&str, &str), credited: (&str, &str)) {
    let mut entry = money.owner.pool().begin().await.unwrap();
    posts(&mut entry, key, &[(debited, AMOUNT), (credited, -AMOUNT)]).await;
    entry.commit().await.unwrap();
}

async fn posts(entry: &mut PgConnection, key: &str, lines: &[((&str, &str), i64)]) {
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
        .bind(key)
        .execute(&mut *entry)
        .await
        .unwrap();
    for ((account, owner), amount) in lines {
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

async fn page(money: &Money, caller: Option<&str>, query: &str) -> (StatusCode, Value) {
    page_of(money, NEW_ENTRIES, caller, query).await
}

async fn page_of(
    money: &Money,
    route: &str,
    caller: Option<&str>,
    query: &str,
) -> (StatusCode, Value) {
    let mut request = money
        .client()
        .get(format!("{}{route}{query}", money.service));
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

struct Walked {
    found: BTreeSet<(String, String)>,
    read: u64,
    until: String,
    incarnation: Value,
}

async fn walked(money: &Money, size: usize, from: Option<&str>) -> Walked {
    let (mut after, mut until) = (from.map(str::to_owned), None::<String>);
    let (mut found, mut read) = (BTreeSet::new(), 0);
    loop {
        let mut query = format!("?size={size}");
        for (name, place) in [("after", &after), ("until", &until)] {
            if let Some(place) = place {
                query.push_str(&format!("&{name}={place}"));
            }
        }
        let (status, answer) = page(money, Some(CALLER), &query).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer.get("after"), Some(&json!(after)), "{answer}");
        let entries = answer["entries"].as_array().unwrap();
        assert_eq!(answer["read"], answer["counted"], "{answer}");
        assert_eq!(
            answer["countedOfRemittances"].as_u64(),
            u64::try_from(entries.len()).ok(),
            "{answer}"
        );
        assert_eq!(answer["entriesWithoutATransactionId"], false, "{answer}");
        for entry in entries {
            let text = |field: &str| entry[field].as_str().unwrap().to_owned();
            assert!(text("postingXid").parse::<u64>().is_ok(), "{entry}");
            assert_eq!(entry.as_object().unwrap().len(), 3, "{entry}");
            assert!(found.insert((text("remittanceId"), text("key"))));
        }
        read += answer["read"].as_u64().unwrap();
        let told = answer["until"].as_str().unwrap().to_owned();
        assert!(until.is_none_or(|until| until == told), "{answer}");
        until = Some(told);
        match answer["next"].as_str() {
            Some(next) => after = Some(next.to_owned()),
            None => {
                return Walked {
                    found,
                    read,
                    until: until.unwrap(),
                    incarnation: answer["incarnation"].clone(),
                };
            }
        }
    }
}

struct WalkedByKey {
    found: BTreeSet<(String, String)>,
    read: u64,
    pages: usize,
}

async fn walked_by_key(money: &Money, size: usize, until: Option<&str>) -> WalkedByKey {
    let (mut after, mut until) = (None::<String>, until.map(str::to_owned));
    let (mut found, mut read, mut pages) = (BTreeSet::new(), 0, 0);
    let mut last = String::new();
    loop {
        let mut query = format!("?size={size}");
        for (name, place) in [("after", &after), ("until", &until)] {
            if let Some(place) = place {
                query.push_str(&format!("&{name}={place}"));
            }
        }
        let (status, answer) = page_of(money, OLD_ENTRIES, Some(CALLER), &query).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer.as_object().unwrap().len(), 8, "{answer}");
        assert_eq!(answer.get("after"), Some(&json!(after)), "{answer}");
        let entries = answer["entries"].as_array().unwrap();
        assert_eq!(answer["read"], answer["counted"], "{answer}");
        assert_eq!(
            answer["countedOfRemittances"].as_u64(),
            u64::try_from(entries.len()).ok(),
            "{answer}"
        );
        assert!(answer["watermark"].as_str().unwrap().parse::<u64>().is_ok());
        for entry in entries {
            let text = |field: &str| entry[field].as_str().unwrap().to_owned();
            assert_eq!(entry.as_object().unwrap().len(), 2, "{entry}");
            assert!(last < text("key"), "{entry} after {last}");
            last = text("key");
            assert!(found.insert((text("remittanceId"), text("key"))));
        }
        read += answer["read"].as_u64().unwrap();
        pages += 1;
        let told = answer["until"].as_str().unwrap().to_owned();
        assert!(until.is_none_or(|until| until == told), "{answer}");
        until = Some(told);
        match answer["next"].as_str() {
            Some(next) => after = Some(next.to_owned()),
            None => return WalkedByKey { found, read, pages },
        }
    }
}

fn cursor_of(key: &str) -> String {
    key.bytes().map(|byte| format!("{byte:02x}")).collect()
}

#[tokio::test]
async fn the_walk_by_key_names_the_entries_the_walk_by_transaction_names_whatever_the_size_of_a_page()
 {
    let money = Money::start().await;
    let (status, empty) = page_of(&money, OLD_ENTRIES, Some(CALLER), "").await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(
        (
            &empty["entries"],
            &empty["until"],
            &empty["next"],
            &empty["read"]
        ),
        (&json!([]), &Value::Null, &Value::Null, &json!(0)),
        "{empty}"
    );
    let made = a_remittance_of_every_path(&money).await;
    entries_of_the_other_flows(&money, &made.sender).await;
    let mut of_remittances = made.entries();
    of_remittances.extend(entries_named_like_those_of_a_remittance(&money).await);
    closed(&money).await;
    let journaled: i64 = sqlx::query_scalar("SELECT count(*) FROM ledger_entry")
        .fetch_one(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(walked(&money, 1_000, None).await.found, of_remittances);

    for size in [1, 2, 7, 1_000] {
        let walk = walked_by_key(&money, size, None).await;
        assert_eq!(walk.found, of_remittances, "{size}");
        assert_eq!(i64::try_from(walk.read).unwrap(), journaled, "{size}");
        assert_eq!(
            walk.pages,
            usize::try_from(journaled).unwrap() / size + 1,
            "{size}"
        );
    }

    let keys: Vec<String> =
        sqlx::query_scalar("SELECT entry_key::text FROM ledger_entry ORDER BY entry_key")
            .fetch_all(money.owner.pool())
            .await
            .unwrap();
    let middle = &keys[keys.len() / 2];
    let first_half = walked_by_key(&money, 3, Some(&cursor_of(middle))).await;
    assert_eq!(first_half.read, u64::try_from(keys.len() / 2 + 1).unwrap());
    let position = |key: &String| keys.iter().position(|kept| kept == key).unwrap();
    assert_eq!(
        first_half.found,
        of_remittances
            .iter()
            .filter(|(_, key)| position(key) <= keys.len() / 2)
            .cloned()
            .collect()
    );
    journal(
        &money,
        "zzz-posted-after-the-end",
        BANK,
        ("WALLET", &made.sender),
    )
    .await;
    let later = walked_by_key(&money, 1_000, Some(&cursor_of(keys.last().unwrap()))).await;
    assert_eq!(i64::try_from(later.read).unwrap(), journaled);
}

async fn entries_of_the_other_flows(money: &Money, payer: &str) {
    let top_up = format!("/ledger/top-ups/{}/credit", new_request_id());
    let (status, answer) = money
        .send(
            money
                .client()
                .post(format!("{}{top_up}", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-service", "wallet-service")
                .body(json!({"membershipId": new_member(), "amount": AMOUNT}).to_string()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let merchant = new_member();
    let transfer = format!("payout-{}", new_request_id());
    money
        .pay("payment-71-decrease", payer, &merchant, 3_000, "90")
        .await;
    done(
        money,
        "/ledger/payouts",
        json!({"paymentId": "71", "debitRequestId": "payment-71-decrease", "merchantId": merchant, "amount": 2_910}),
    )
    .await;
    done(money, "/ledger/payouts/confirm", json!({"paymentId": "71"})).await;
    done(
        money,
        "/ledger/bank-claims/paid-twice",
        json!({"requestId": transfer, "paymentId": "71", "merchantId": merchant, "amount": 2_910}),
    )
    .await;
    done(
        money,
        "/ledger/bank-claims/recover",
        json!({
            "requestId": transfer,
            "staff": "operator-kim",
            "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
            "reason": "The merchant sent the second payout back",
            "reference": "BANK-STATEMENT-1209"
        }),
    )
    .await;
    for (key, account) in [
        ("payout:71", ("BANK_TRANSFER_CLEARING", "payout:71")),
        (
            "confirmed:payout:71",
            ("BANK_TRANSFER_CLEARING", "payout:71"),
        ),
        (
            &format!("confirmed:payout:71:again:{transfer}"),
            ("PAID_AHEAD_OF_BANK", transfer.as_str()),
        ),
        (
            &format!("recovered:{transfer}"),
            ("PAID_AHEAD_OF_BANK", transfer.as_str()),
        ),
    ] {
        assert_eq!(
            money
                .count(
                    match account.0 {
                        "PAID_AHEAD_OF_BANK" => {
                            "SELECT count(*) FROM ledger_line WHERE entry_key = $1 \
                             AND account_type = 'PAID_AHEAD_OF_BANK' AND account_owner LIKE 'payout-%'"
                        }
                        _ => {
                            "SELECT count(*) FROM ledger_line WHERE entry_key = $1 \
                             AND account_type = 'BANK_TRANSFER_CLEARING' AND account_owner = 'payout:71'"
                        }
                    },
                    key
                )
                .await,
            1,
            "{key}"
        );
    }

    for (key, account) in [
        ("opening:7", ("WALLET", "7")),
        ("remittance--decrease", ("WALLET", "7")),
        ("remittance-7-transfer", ("WALLET", "7")),
        ("remittance-7-decrease-", ("WALLET", "7")),
        ("top-up-remittance-7-increase", ("WALLET", "7")),
        ("REMITTANCE-7-decrease", ("WALLET", "7")),
        ("confirmed:remittance-7-increase", ("WALLET", "7")),
        ("returned:remittance-7-decrease", ("WALLET", "7")),
        ("confirmed:payout:remittance-7-decrease", ("WALLET", "7")),
        ("by-hand-1", ("BANK_TRANSFER_CLEARING", "payout:9")),
        (
            "by-hand-2",
            ("BANK_TRANSFER_CLEARING", "remittance-7-increase"),
        ),
        ("by-hand-3", ("RECHARGE_SUSPENSE", "remittance-7-decrease")),
        ("by-hand-4", ("WALLET", "remittance-7-decrease")),
        ("by-hand-5", ("PAID_AHEAD_OF_BANK", "remittance--decrease")),
    ] {
        journal(money, key, BANK, account).await;
    }
}

async fn entries_named_like_those_of_a_remittance(money: &Money) -> BTreeSet<(String, String)> {
    let named = [
        (
            "not-a-uuid",
            "remittance-not-a-uuid-decrease",
            ("WALLET", "7"),
        ),
        (
            "a-increase",
            "remittance-a-increase-decrease",
            ("WALLET", "7"),
        ),
        (
            "a-decrease",
            "remittance-a-decrease-refund",
            ("WALLET", "7"),
        ),
        (
            "two\nlines",
            "remittance-two\nlines-increase",
            ("WALLET", "7"),
        ),
        ("--", "remittance----decrease", ("WALLET", "7")),
        (
            "\u{c1a1}\u{ae08}",
            "not-paid:remittance-\u{c1a1}\u{ae08}-decrease",
            ("WALLET", "7"),
        ),
        (
            "of-the-owner",
            "by-hand-6",
            ("PAID_AHEAD_OF_BANK", "remittance-of-the-owner-decrease"),
        ),
        (
            "of-the-owner",
            "by-hand-7",
            ("BANK_TRANSFER_CLEARING", "remittance-of-the-owner-decrease"),
        ),
        (
            "of-the-key",
            "remittance-of-the-key-refund",
            ("BANK_TRANSFER_CLEARING", "remittance-of-the-owner-decrease"),
        ),
    ];
    for (_, key, account) in named {
        journal(money, key, BANK, account).await;
    }
    journal(
        money,
        "by-hand-8",
        ("BANK_TRANSFER_CLEARING", "remittance-of-two-b-decrease"),
        ("PAID_AHEAD_OF_BANK", "remittance-of-two-a-decrease"),
    )
    .await;
    named
        .into_iter()
        .map(|(id, key, _)| (id, key))
        .chain([("of-two-a", "by-hand-8")])
        .map(|(id, key)| (id.to_owned(), key.to_owned()))
        .collect()
}

#[tokio::test]
async fn the_walk_names_the_remittance_of_each_entry_and_tells_no_entry_of_another_flow() {
    let money = Money::start().await;
    let made = a_remittance_of_every_path(&money).await;
    entries_of_the_other_flows(&money, &made.sender).await;
    let mut of_remittances = made.entries();
    of_remittances.extend(entries_named_like_those_of_a_remittance(&money).await);
    closed(&money).await;
    let journaled: i64 = sqlx::query_scalar("SELECT count(*) FROM ledger_entry")
        .fetch_one(money.owner.pool())
        .await
        .unwrap();
    assert!(journaled > i64::try_from(of_remittances.len()).unwrap() + 18);

    for size in [1, 2, 7, 1_000] {
        let walk = walked(&money, size, None).await;
        assert_eq!(walk.found, of_remittances, "{size}");
        assert_eq!(i64::try_from(walk.read).unwrap(), journaled, "{size}");
        assert!(
            walk.incarnation
                .as_str()
                .is_some_and(|told| told.len() == 36)
        );
    }

    let of_the_paths = made.entries();
    let by_remittance: BTreeMap<&str, BTreeSet<&str>> =
        of_the_paths
            .iter()
            .fold(BTreeMap::new(), |mut keys, (id, key)| {
                keys.entry(id.as_str()).or_default().insert(key.as_str());
                keys
            });
    let asked: Vec<&str> = by_remittance.keys().copied().collect();
    let answer = named(&money, &asked).await;
    for (remittance, keys) in answer["remittances"]
        .as_array()
        .unwrap()
        .iter()
        .zip(by_remittance.values())
    {
        let told: BTreeSet<&str> = remittance["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["key"].as_str().unwrap())
            .collect();
        assert_eq!(&told, keys, "{remittance}");
    }
}

#[tokio::test]
async fn the_remittances_are_answered_in_the_order_sent_with_four_lines_at_most_and_the_real_count()
{
    let money = Money::start().await;
    let sender = money.member_with_balance(100_000).await;
    let (first, second, unknown) = (
        debited(&money, &sender, false).await,
        debited(&money, &sender, true).await,
        new_request_id(),
    );
    let (wide, longest) = ("wide\u{c1a1}\u{ae08}", "a".repeat(225));
    let mut entry = money.owner.pool().begin().await.unwrap();
    posts(
        &mut entry,
        &debit_of(wide),
        &[
            (("WALLET", "7"), 6_000),
            (BANK, -1_000),
            (("FEE_REVENUE", ""), -1_000),
            (("WALLET", "8"), -1_000),
            (("WALLET", "9"), -1_000),
            (("WALLET", "10"), -2_000),
        ],
    )
    .await;
    posts(
        &mut entry,
        &format!("recovered:{}", debit_of(&longest)),
        &[(BANK, 1), (("WALLET", "7"), -1)],
    )
    .await;
    entry.commit().await.unwrap();

    for asked in [
        [second.as_str(), wide, &unknown, &first, &longest],
        [&longest, &first, &unknown, wide, &second],
    ] {
        let answer = named(&money, &asked).await;
        let remittances = answer["remittances"].as_array().unwrap();
        let ids: Vec<&str> = remittances
            .iter()
            .map(|remittance| remittance["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, asked, "{answer}");
        for (id, remittance) in asked.iter().zip(remittances) {
            let entries = remittance["entries"].as_array().unwrap();
            assert_eq!(remittance["bankClaim"], Value::Null, "{answer}");
            if *id == unknown {
                assert_eq!(entries.len(), 0, "{answer}");
                continue;
            }
            assert_eq!(entries.len(), 1, "{answer}");
            let (role, lines, count) = match *id {
                id if id == wide => ("DEBIT", 4, 6),
                id if id == longest => ("RECOVERED", 2, 2),
                _ => ("DEBIT", 2, 2),
            };
            assert_eq!(entries[0]["role"], role, "{answer}");
            assert_eq!(entries[0]["lines"].as_array().unwrap().len(), lines);
            assert_eq!(entries[0]["lineCount"], count, "{answer}");
            assert!(!entries[0].as_object().unwrap().contains_key("refunds"));
        }
    }
    let answer = named(&money, &[wide]).await;
    let shown: Vec<i64> = answer["remittances"][0]["entries"][0]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line["amount"].as_i64().unwrap())
        .collect();
    assert_eq!(shown, [6_000, -1_000, -1_000, -1_000]);
}

#[tokio::test]
async fn an_entry_posted_between_the_walk_and_the_question_by_id_is_behind_the_watermark() {
    let money = Money::start().await;
    let sender = money.member_with_balance(100_000).await;
    closed(&money).await;
    let from = walked(&money, 10, None).await.until;
    let early = new_request_id();
    let mut open = money.owner.pool().begin().await.unwrap();
    posts(
        &mut open,
        &debit_of(&early),
        &[(("WALLET", "7"), AMOUNT), (BANK, -AMOUNT)],
    )
    .await;
    let held: u64 = sqlx::query_scalar::<_, String>("SELECT pg_current_xact_id()::text")
        .fetch_one(&mut *open)
        .await
        .unwrap()
        .parse()
        .unwrap();
    let late = debited(&money, &sender, false).await;

    let while_open = walked(&money, 10, Some(&from)).await;
    assert_eq!((while_open.found.len(), while_open.read), (0, 0));
    assert!(while_open.until.parse::<u64>().unwrap() <= held);
    let answer = named(&money, &[&early, &late]).await;
    assert_eq!(answer["remittances"][0]["entries"], json!([]));
    assert_eq!(
        answer["remittances"][1]["entries"][0]["key"],
        debit_of(&late).as_str()
    );
    let posted_under: u64 = sqlx::query_scalar::<_, String>(
        "SELECT posting_xid::text FROM ledger_entry WHERE entry_key = $1",
    )
    .bind(debit_of(&late))
    .fetch_one(money.owner.pool())
    .await
    .unwrap()
    .parse()
    .unwrap();
    let watermark: u64 = answer["watermark"].as_str().unwrap().parse().unwrap();
    assert!(watermark <= held && held < posted_under, "{answer}");

    open.commit().await.unwrap();
    closed(&money).await;
    let after = walked(&money, 1, Some(&while_open.until)).await;
    let both: BTreeSet<(String, String)> = [&early, &late]
        .into_iter()
        .map(|id| (id.clone(), debit_of(id)))
        .collect();
    assert_eq!(after.found, both);
    assert_eq!(after.read, 2);
    let answer = named(&money, &[&early, &late]).await;
    assert_eq!(
        answer["remittances"][0]["entries"][0]["key"],
        debit_of(&early).as_str()
    );
    assert!(
        answer["watermark"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            > posted_under
    );
}

#[tokio::test]
async fn a_ledger_that_went_back_refuses_the_walk_and_still_answers_the_question_by_id() {
    let money = Money::start().await;
    let sender = money.member_with_balance(100_000).await;
    let id = debited(&money, &sender, false).await;
    closed(&money).await;
    let (status, answer) = page(&money, Some(CALLER), "").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let ahead = answer["watermark"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap()
        + 1_000_000;
    for query in [
        format!("?after={ahead}"),
        format!("?after={ahead}.61"),
        format!("?until={ahead}"),
    ] {
        let (status, refused) = page(&money, Some(CALLER), &query).await;
        assert_eq!(status, StatusCode::CONFLICT, "{query} {refused}");
        assert_eq!(refused["error"], "LEDGER_WENT_BACK", "{query}");
    }

    let changed =
        sqlx::query("UPDATE ledger_entry SET posting_xid = '900000000'::xid8 WHERE entry_key = $1")
            .bind(debit_of(&id))
            .execute(money.owner.pool())
            .await
            .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    let (status, refused) = page(&money, Some(CALLER), "").await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "LEDGER_WENT_BACK");
    let answer = named(&money, &[&id]).await;
    assert_eq!(
        answer["remittances"][0]["entries"][0]["key"],
        debit_of(&id).as_str()
    );
}

#[tokio::test]
async fn only_the_service_of_the_remittances_may_ask_and_only_in_the_form_of_each_question() {
    let money = Money::start().await;
    let ids = |count: usize| {
        (0..count)
            .map(|_| json!(new_request_id()))
            .collect::<Vec<_>>()
    };
    let one = json!({"remittances": ids(1)});
    for caller in [
        "wallet-service",
        "payment-service",
        "banking-service",
        "money-service",
    ] {
        let (status, refused) = page(&money, Some(caller), "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "REMITTANCES_NOT_FOR_THIS_SERVICE");
        let (status, refused) = page_of(&money, OLD_ENTRIES, Some(caller), "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "REMITTANCES_NOT_FOR_THIS_SERVICE");
        let (status, refused) = asked(&money, Some(("x-jaypay-service", caller)), &one).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "REMITTANCES_NOT_FOR_THIS_SERVICE");
    }
    for route in [NEW_ENTRIES, OLD_ENTRIES] {
        let (status, refused) = page_of(&money, route, None, "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "SERVICE_NOT_NAMED");
    }
    for header in [None, Some(("x-jaypay-staff", "operator-kim"))] {
        let (status, refused) = asked(&money, header, &one).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "SERVICE_NOT_NAMED");
    }

    let twice = new_request_id();
    for wrong in [
        json!({}),
        json!({"remittances": null}),
        json!({"remittances": "r-1"}),
        json!({"remittances": []}),
        json!({"remittances": [twice, twice]}),
        json!({"remittances": [""]}),
        json!({"remittances": ["a".repeat(226)]}),
        json!({"remittances": ["a\u{0}b"]}),
        json!({"remittances": [7]}),
        json!({"remittances": [null]}),
        json!({"remittances": [{"id": twice}]}),
        json!({"remittances": [{"id": twice, "refundedBy": "r-1"}]}),
        json!({"remittances": [[twice]]}),
        json!({"remittances": ids(201)}),
    ] {
        let (status, refused) = asked(&money, Some(("x-jaypay-service", CALLER)), &wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong} {refused}");
        assert_eq!(refused["error"], "INVALID_REMITTANCES", "{wrong}");
    }
    let most = json!({"remittances": ids(200)});
    let (status, answer) = asked(&money, Some(("x-jaypay-service", CALLER)), &most).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let told: Vec<&Value> = answer["remittances"]
        .as_array()
        .unwrap()
        .iter()
        .map(|remittance| {
            assert_eq!(remittance["entries"], json!([]));
            &remittance["id"]
        })
        .collect();
    let sent: Vec<&Value> = most["remittances"].as_array().unwrap().iter().collect();
    assert_eq!(told, sent);
    let (status, answer) = asked(
        &money,
        Some(("x-jaypay-service", CALLER)),
        &json!({"remittances": [twice, "a".repeat(225)]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    for query in [
        "?size=0",
        "?size=1001",
        "?size=ten",
        "?size=1&size=1",
        "?after=",
        "?after=abc",
        "?after=007",
        "?after=5.",
        "?after=5.6A",
        "?after=5&after=5",
        "?until=5.61",
        "?until=5&until=5",
        "?after=6&until=5",
        "?remittanceId=r-1",
    ] {
        let (status, refused) = page(&money, Some(CALLER), query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query} {refused}");
        assert_eq!(refused["error"], "INVALID_PAGE", "{query}");
    }
    let long = "61".repeat(256);
    for query in [
        "?size=0".to_owned(),
        "?size=1001".to_owned(),
        "?size=ten".to_owned(),
        "?size=1&size=1".to_owned(),
        "?after=".to_owned(),
        "?after=abc".to_owned(),
        "?after=6A".to_owned(),
        "?after=00".to_owned(),
        "?after=61&after=61".to_owned(),
        "?until=6g".to_owned(),
        "?until=61&until=61".to_owned(),
        "?after=62&until=61".to_owned(),
        "?requestId=r-1".to_owned(),
        format!("?after={long}"),
    ] {
        let (status, refused) = page_of(&money, OLD_ENTRIES, Some(CALLER), &query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query} {refused}");
        assert_eq!(refused["error"], "INVALID_PAGE", "{query}");
    }
    let (status, answer) = page_of(&money, OLD_ENTRIES, Some(CALLER), "?after=61&until=61").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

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
    "bank_claim",
    "wallet_change",
    "wallet"
);

async fn kept_by_the_ledger(money: &Money) -> Vec<String> {
    sqlx::query_scalar(KEPT_BY_THE_LEDGER)
        .fetch_one(money.owner.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn the_questions_about_remittances_change_no_row_of_the_ledger() {
    let money = Money::start().await;
    let made = a_remittance_of_every_path(&money).await;
    closed(&money).await;
    let before = kept_by_the_ledger(&money).await;
    assert!(before.iter().take(6).all(|rows| !rows.is_empty()));

    assert_eq!(
        walked(&money, 2, None).await.found.len(),
        made.entries().len()
    );
    named(
        &money,
        &[
            &made.recovered,
            &made.refunded_by_another.0,
            &new_request_id(),
        ],
    )
    .await;
    let (status, _) = page(&money, Some(CALLER), "?after=1&until=18446744073709551615").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        walked_by_key(&money, 2, None).await.found.len(),
        made.entries().len()
    );

    assert_eq!(kept_by_the_ledger(&money).await, before);
}

#[tokio::test]
async fn the_questions_about_remittances_find_every_row_by_an_index() {
    let money = Money::start().await;
    let mut session = money.database.pool().acquire().await.unwrap();
    sqlx::query("SET enable_seqscan = off")
        .execute(&mut *session)
        .await
        .unwrap();
    for question in [
        WALKED_AMONG,
        COUNTED_BETWEEN,
        OLD_ENTRIES_AFTER,
        OLD_ENTRIES_COUNTED_AFTER,
        REFUNDS_KEPT,
        ENTRIES_KEPT,
        CLAIMS_KEPT,
    ] {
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
