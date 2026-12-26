mod support;

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use axum::{Json, Router, http::StatusCode, response::IntoResponse};
use serde_json::{Value, json};
use support::{
    Postgres,
    ledger::{MoneyLedger, asking},
    serve,
};
use uuid::Uuid;
use wallet_service::{
    adapter::ledger::{
        ENTRIES_WALKED_AT_ONCE, EntriesNamed, Held, LedgerAnswer, LedgerStep, NewEntries,
        NotWalked, RecordsRead, TOP_UPS_ASKED_AT_ONCE, Walk,
    },
    domain::top_up_check::{Records, TopUpResult},
};

const AMOUNT: i64 = 7_000;
const MEMBER: &str = "7";

async fn answering(status: StatusCode, body: Value) -> (String, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = asked.clone();
    let router = Router::new().fallback(move || {
        let body = body.clone();
        counted.fetch_add(1, Ordering::SeqCst);
        async move { (status, Json(body)).into_response() }
    });
    (serve(router).await, asked)
}

async fn records_told(body: Value, ids: &[&str]) -> Result<RecordsRead, String> {
    let ids: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
    let (url, _) = answering(StatusCode::OK, body).await;
    asking(&url)
        .records(&ids)
        .await
        .map_err(|failure| failure.to_string())
}

fn credit(id: &str) -> Value {
    json!({
        "entryKey": id,
        "requestId": id,
        "recordedAt": "2026-12-20T01:02:03.000004Z",
        "lines": [
            {"accountType": "BANK", "accountOwner": "", "currency": "KRW", "amount": AMOUNT},
            {"accountType": "WALLET", "accountOwner": MEMBER, "currency": "KRW", "amount": -AMOUNT},
        ],
    })
}

fn nothing(id: &str) -> Value {
    json!({
        "requestId": id, "records": "NOTHING",
        "membershipId": null, "amount": null, "result": null, "entries": [],
    })
}

fn disagrees(id: &str) -> Value {
    let mut top_up = nothing(id);
    top_up["records"] = json!("DISAGREES");
    top_up["entries"] = json!([credit(id)]);
    top_up
}

fn agrees(id: &str) -> Value {
    json!({
        "requestId": id, "records": "AGREES",
        "membershipId": MEMBER, "amount": AMOUNT, "result": "SUCCEEDED", "entries": [credit(id)],
    })
}

fn told(top_ups: &[Value]) -> Value {
    json!({"topUps": top_ups, "readAt": "2026-12-20T01:02:03Z", "watermark": "812"})
}

fn with(mut value: Value, field: &str, new: Value) -> Value {
    *value.pointer_mut(field).unwrap() = new;
    value
}

fn without(mut value: Value, field: &str) -> Value {
    value.as_object_mut().unwrap().remove(field).unwrap();
    value
}

#[tokio::test]
async fn each_top_up_asked_for_is_read_with_what_the_ledger_keeps_of_it() {
    let read = records_told(
        told(&[agrees("r-1"), nothing("r-2"), disagrees("r-3")]),
        &["r-3", "r-1", "r-2"],
    )
    .await
    .unwrap();

    assert_eq!(read.watermark, 812);
    assert_eq!(read.top_ups.len(), 3);
    let Records::Agrees(answer) = &read.top_ups["r-1"] else {
        panic!("{read:?}");
    };
    assert_eq!(
        (answer.member.as_str(), answer.amount, answer.result),
        (MEMBER, AMOUNT, TopUpResult::Succeeded)
    );
    assert_eq!(answer.entries[0].key, "r-1");
    assert_eq!(answer.entries[0].lines[1].account, "WALLET");
    assert_eq!(answer.entries[0].lines[1].amount, -AMOUNT);
    assert_eq!(read.top_ups["r-2"], Records::Nothing);
    assert!(
        matches!(&read.top_ups["r-3"], Records::Disagrees { entries, .. } if entries.len() == 1)
    );
}

#[tokio::test]
async fn an_answer_about_other_top_ups_than_were_asked_for_is_no_answer() {
    for (why, top_ups) in [
        ("one is left out", vec![nothing("r-1")]),
        (
            "one came twice",
            vec![nothing("r-1"), nothing("r-1"), nothing("r-2")],
        ),
        (
            "one came instead of another",
            vec![nothing("r-1"), nothing("r-3")],
        ),
        (
            "one was not asked for",
            vec![nothing("r-1"), nothing("r-2"), nothing("r-3")],
        ),
    ] {
        let read = records_told(told(&top_ups), &["r-1", "r-2"]).await;
        assert!(read.is_err(), "{why}: {read:?}");
    }
}

#[tokio::test]
async fn records_that_break_the_contract_are_a_failed_request_and_not_a_finding() {
    let of_another = with(credit("r-1"), "/requestId", json!("r-2"));
    for (why, top_up) in [
        (
            "an entry of another top-up",
            with(agrees("r-1"), "/entries", json!([of_another])),
        ),
        (
            "nothing with an entry",
            with(nothing("r-1"), "/entries", json!([credit("r-1")])),
        ),
        (
            "nothing with a member",
            with(nothing("r-1"), "/membershipId", json!(MEMBER)),
        ),
        (
            "nothing with an amount",
            with(nothing("r-1"), "/amount", json!(AMOUNT)),
        ),
        (
            "nothing with a result",
            with(nothing("r-1"), "/result", json!("FAILED")),
        ),
        (
            "a disagreement with a member",
            with(disagrees("r-1"), "/membershipId", json!(MEMBER)),
        ),
        (
            "an agreement without a member",
            with(agrees("r-1"), "/membershipId", Value::Null),
        ),
        (
            "an agreement without an amount",
            with(agrees("r-1"), "/amount", Value::Null),
        ),
        (
            "an agreement without a result",
            with(agrees("r-1"), "/result", Value::Null),
        ),
        (
            "a result nobody knows",
            with(agrees("r-1"), "/result", json!("UNKNOWN")),
        ),
        (
            "records nobody knows",
            with(nothing("r-1"), "/records", json!("UNSURE")),
        ),
        (
            "an entry without a time",
            with(agrees("r-1"), "/entries/0/recordedAt", json!("yesterday")),
        ),
    ] {
        let read = records_told(told(&[top_up]), &["r-1"]).await;
        assert!(read.is_err(), "{why}: {read:?}");
    }
    let unmarked = with(told(&[nothing("r-1")]), "/watermark", json!("soon"));
    assert!(records_told(unmarked, &["r-1"]).await.is_err());
}

#[tokio::test]
async fn an_answer_of_the_money_service_before_is_refused_whatever_its_records_are() {
    for top_up in [nothing("r-1"), disagrees("r-1"), agrees("r-1")] {
        assert!(
            records_told(told(std::slice::from_ref(&top_up)), &["r-1"])
                .await
                .is_ok()
        );
        for field in ["membershipId", "amount", "result"] {
            let read = records_told(told(&[without(top_up.clone(), field)]), &["r-1"]).await;
            assert!(
                read.as_ref().is_err_and(|failure| failure.contains(field)),
                "{field} of {top_up}: {read:?}"
            );
        }
    }
}

fn posted(id: &str, transaction: u64) -> Value {
    let mut entry = credit(id);
    entry["postingXid"] = json!(transaction.to_string());
    entry
}

fn page(entries: &[Value], read: usize, next: Option<&str>) -> Value {
    json!({
        "entries": entries, "ofAnotherFlow": 0, "after": "700", "until": "800", "next": next,
        "read": read, "counted": read, "countedOfTopUps": entries.len(), "watermark": "812",
        "incarnation": "one", "entriesWithoutATransactionId": false,
    })
}

async fn walked(body: Value) -> Result<NewEntries, String> {
    asked_for(body, Some("700"), Some("800")).await
}

async fn asked_for(
    body: Value,
    after: Option<&str>,
    until: Option<&str>,
) -> Result<NewEntries, String> {
    let (url, _) = answering(StatusCode::OK, body).await;
    let walk = Walk {
        after,
        until,
        size: 3,
    };
    asking(&url)
        .new_entries(&walk)
        .await
        .map_err(|failure| failure.to_string())
}

#[tokio::test]
async fn a_page_of_the_walk_that_covers_its_part_of_the_journal_is_read() {
    let full = page(
        &[posted("r-1", 700), posted("r-2", 750)],
        3,
        Some("750.7231"),
    );
    let read = walked(full).await.unwrap();
    assert_eq!(
        (read.read, read.next.as_deref(), read.until.as_str()),
        (3, Some("750.7231"), "800")
    );
    assert_eq!((read.entries.len(), read.watermark), (2, 812));
    assert_eq!(read.incarnation.as_deref(), Some("one"));
    assert_eq!(read.entries[1].request_id, "r-2");

    let last = walked(page(&[], 2, None)).await.unwrap();
    assert_eq!((last.read, last.next), (2, None));

    let first = with(page(&[posted("r-1", 3)], 2, None), "/after", Value::Null);
    let read = asked_for(first.clone(), None, None).await.unwrap();
    assert_eq!(read.until, "800");
    let of_no_incarnation = with(first, "/incarnation", Value::Null);
    let read = asked_for(of_no_incarnation, None, None).await.unwrap();
    assert_eq!(read.incarnation, None);
}

#[tokio::test]
async fn a_page_without_one_of_the_fields_that_tell_what_it_covers_is_refused() {
    let last = page(&[], 2, None);
    for field in [
        "after",
        "until",
        "next",
        "read",
        "counted",
        "countedOfTopUps",
        "ofAnotherFlow",
        "watermark",
        "incarnation",
    ] {
        let read = walked(without(last.clone(), field)).await;
        assert!(
            read.as_ref().is_err_and(|failure| failure.contains(field)),
            "{field}: {read:?}"
        );
    }
    let read = walked(page(&[credit("r-1")], 2, None)).await;
    assert!(
        read.as_ref()
            .is_err_and(|failure| failure.contains("postingXid")),
        "{read:?}"
    );
}

#[tokio::test]
async fn a_page_that_does_not_cover_what_was_asked_is_refused() {
    let three: Vec<Value> = (0..3)
        .map(|entry| posted(&format!("r-{entry}"), 700 + entry))
        .collect();
    let full = page(&three, 3, Some("702.7231"));
    let last = page(&[], 2, None);
    assert!(walked(full.clone()).await.is_ok());
    assert!(walked(last.clone()).await.is_ok());
    for (why, body) in [
        (
            "the page of another place",
            with(last.clone(), "/after", json!("701")),
        ),
        (
            "the first page of a walk",
            with(last.clone(), "/after", Value::Null),
        ),
        ("another end", with(last.clone(), "/until", json!("799"))),
        (
            "an end behind the watermark",
            with(last.clone(), "/watermark", json!("799")),
        ),
        (
            "a watermark that is no transaction",
            with(last.clone(), "/watermark", json!("eight")),
        ),
        (
            "a next that skips entries",
            with(full.clone(), "/counted", json!(2_000)),
        ),
        (
            "a next that goes back",
            with(full.clone(), "/counted", json!(0)),
        ),
        (
            "the place that was sent",
            with(full.clone(), "/next", json!("700")),
        ),
        (
            "a next that names no entry",
            with(full.clone(), "/next", json!("702")),
        ),
        (
            "a next before the last entry shown",
            with(full.clone(), "/next", json!("701.7231")),
        ),
        (
            "a next behind the end",
            with(full.clone(), "/next", json!("800.7231")),
        ),
        (
            "a full page that says it is the last",
            with(full.clone(), "/next", Value::Null),
        ),
        (
            "a page that is not full and goes on",
            with(last.clone(), "/next", json!("702.7231")),
        ),
        ("more than was asked for", page(&three, 4, None)),
        (
            "an entry of a top-up left out",
            with(full.clone(), "/countedOfTopUps", json!(4)),
        ),
        (
            "more entries than were read",
            with(full.clone(), "/ofAnotherFlow", json!(1)),
        ),
        (
            "an entry shown twice in place of another",
            with(full.clone(), "/entries/2", posted("r-1", 702)),
        ),
        (
            "an entry before the place",
            with(full.clone(), "/entries/0", posted("r-0", 699)),
        ),
        (
            "an entry at the end",
            with(full.clone(), "/entries/2", posted("r-2", 800)),
        ),
        (
            "entries out of their order",
            with(full.clone(), "/entries/0", posted("r-0", 702)),
        ),
        (
            "an entry of no transaction",
            with(full.clone(), "/entries/0/postingXid", json!("07")),
        ),
    ] {
        let read = walked(body).await;
        assert!(read.is_err(), "{why}: {read:?}");
    }
    let from_nowhere = asked_for(last, Some("seven"), Some("800")).await;
    assert!(from_nowhere.is_err(), "{from_nowhere:?}");
}

#[tokio::test]
async fn only_the_refusal_that_says_so_is_read_as_a_ledger_that_went_back() {
    let walk = Walk {
        after: Some("700"),
        until: None,
        size: 3,
    };
    let (url, _) = answering(StatusCode::CONFLICT, json!({"error": "LEDGER_WENT_BACK"})).await;
    let refused = asking(&url).new_entries(&walk).await;
    assert!(matches!(refused, Err(NotWalked::WentBack)), "{refused:?}");

    for (status, body) in [
        (StatusCode::CONFLICT, json!({"error": "ANOTHER"})),
        (
            StatusCode::BAD_REQUEST,
            json!({"error": "LEDGER_WENT_BACK"}),
        ),
        (StatusCode::OK, json!({"error": "LEDGER_WENT_BACK"})),
        (StatusCode::SERVICE_UNAVAILABLE, json!({})),
    ] {
        let (url, _) = answering(status, body).await;
        let refused = asking(&url).new_entries(&walk).await;
        assert!(
            matches!(refused, Err(NotWalked::NotAnswered(_))),
            "{status}: {refused:?}"
        );
    }
}

fn named(top_ups: &[(&str, Vec<Value>)]) -> Value {
    let top_ups: Vec<Value> = top_ups
        .iter()
        .map(|(id, entries)| json!({"requestId": id, "entries": entries}))
        .collect();
    json!({
        "topUps": top_ups, "readAt": "2026-12-20T01:02:03Z", "watermark": "812",
        "incarnation": "one",
    })
}

async fn named_told(body: Value, ids: &[&str]) -> Result<EntriesNamed, String> {
    let ids: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
    let (url, _) = answering(StatusCode::OK, body).await;
    asking(&url)
        .entries_named(&ids)
        .await
        .map_err(|failure| failure.to_string())
}

fn keyed(id: &str, key: &str) -> Value {
    with(credit(id), "/entryKey", json!(key))
}

#[tokio::test]
async fn the_entries_of_the_ids_that_were_asked_are_read_in_the_order_they_were_sent() {
    let told = named(&[
        ("r-2", vec![keyed("r-2", "held:r-2"), keyed("r-2", "r-2")]),
        ("", vec![keyed("", "opening:8")]),
        ("r-1", vec![]),
    ]);
    let read = named_told(told.clone(), &["r-2", "", "r-1"]).await.unwrap();
    assert_eq!(read.watermark, 812);
    let keys: Vec<Vec<&str>> = read
        .top_ups
        .iter()
        .map(|entries| entries.iter().map(|entry| entry.key.as_str()).collect())
        .collect();
    assert_eq!(keys, [vec!["held:r-2", "r-2"], vec!["opening:8"], vec![]]);

    for (why, body, ids) in [
        ("another order", told.clone(), vec!["", "r-2", "r-1"]),
        (
            "an id left out",
            told.clone(),
            vec!["r-2", "", "r-1", "r-3"],
        ),
        ("an id that was not asked", told.clone(), vec!["r-2", ""]),
        (
            "an entry of another id",
            named(&[("r-1", vec![credit("r-2")])]),
            vec!["r-1"],
        ),
        (
            "an entry told twice",
            named(&[("r-1", vec![credit("r-1"), credit("r-1")])]),
            vec!["r-1"],
        ),
        (
            "no watermark",
            without(named(&[("r-1", vec![])]), "watermark"),
            vec!["r-1"],
        ),
    ] {
        let read = named_told(body, &ids).await;
        assert!(read.is_err(), "{why}: {read:?}");
    }
}

#[tokio::test]
async fn a_question_the_ledger_does_not_answer_is_sent_once() {
    let walk = Walk {
        after: None,
        until: None,
        size: 3,
    };
    for status in [
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::SERVICE_UNAVAILABLE,
        StatusCode::BAD_REQUEST,
    ] {
        let (url, asked) = answering(status, json!({"error": "NO"})).await;
        let ledger = asking(&url);
        assert!(ledger.records(&["r-1".to_owned()]).await.is_err());
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert!(ledger.new_entries(&walk).await.is_err());
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        assert!(ledger.entries_named(&["r-1".to_owned()]).await.is_err());
        assert_eq!(asked.load(Ordering::SeqCst), 3);
    }
}

async fn carried(money: &MoneyLedger, step: LedgerStep, id: &str) {
    assert_eq!(
        money.ledger.carry(step, id, MEMBER, AMOUNT).await.unwrap(),
        LedgerAnswer::Carried
    );
}

#[tokio::test]
async fn the_answers_of_money_service_are_read_as_what_they_say() {
    let postgres = Postgres::start().await;
    let money = MoneyLedger::start(&postgres).await;
    let from_the_start = |size| Walk {
        after: None,
        until: None,
        size,
    };
    let empty = money.ledger.new_entries(&from_the_start(2)).await.unwrap();
    assert_eq!((empty.read, empty.next), (0, None));
    assert!(empty.incarnation.is_some());

    let [credited, voided, released, unknown] = std::array::from_fn(|_| Uuid::new_v4().to_string());
    carried(&money, LedgerStep::Credit, &credited).await;
    carried(&money, LedgerStep::Void, &voided).await;
    carried(&money, LedgerStep::Hold(Held::RefusedCharge), &released).await;
    carried(&money, LedgerStep::Release(Held::RefusedCharge), &released).await;

    let ids = [&credited, &voided, &released, &unknown].map(Clone::clone);
    let read = money.ledger.records(&ids).await.unwrap();
    assert!(read.watermark > 0);
    let told = |id: &str| match &read.top_ups[id] {
        Records::Agrees(answer) => {
            assert_eq!((answer.member.as_str(), answer.amount), (MEMBER, AMOUNT));
            Some((answer.result, answer.entries.len()))
        }
        Records::Nothing => None,
        Records::Disagrees { .. } => panic!("{read:?}"),
    };
    assert_eq!(told(&credited), Some((TopUpResult::Succeeded, 1)));
    assert_eq!(told(&voided), Some((TopUpResult::Failed, 0)));
    assert_eq!(told(&released), Some((TopUpResult::Failed, 2)));
    assert_eq!(told(&unknown), None);

    sqlx::query("DELETE FROM ledger_command WHERE business_id = $1")
        .bind(&credited)
        .execute(&money.pool)
        .await
        .unwrap();
    let alone = std::slice::from_ref(&credited);
    let read = money.ledger.records(alone).await.unwrap();
    assert!(
        matches!(&read.top_ups[&credited], Records::Disagrees { entries, .. } if entries.len() == 1)
    );

    let of_the_released = [format!("held:{released}"), format!("released:{released}")];
    let asked = [&released, &unknown, &credited].map(Clone::clone);
    let named = money.ledger.entries_named(&asked).await.unwrap();
    let keys: Vec<Vec<&str>> = named
        .top_ups
        .iter()
        .map(|entries| entries.iter().map(|entry| entry.key.as_str()).collect())
        .collect();
    assert_eq!(
        keys,
        [
            of_the_released.iter().map(String::as_str).collect(),
            vec![],
            vec![credited.as_str()]
        ]
    );

    for size in [1, 2, 3, ENTRIES_WALKED_AT_ONCE] {
        let (mut after, mut until, mut keys) = (None::<String>, None::<String>, BTreeSet::new());
        loop {
            let walk = Walk {
                after: after.as_deref(),
                until: until.as_deref(),
                size,
            };
            let page = money.ledger.new_entries(&walk).await.unwrap();
            assert_eq!(page.incarnation, empty.incarnation);
            for entry in page.entries {
                assert!(keys.insert(entry.key));
            }
            until = Some(page.until);
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        let mut posted = BTreeSet::from(of_the_released.clone());
        posted.insert(credited.clone());
        assert_eq!(keys, posted, "{size}");
    }
}

#[tokio::test]
async fn as_many_top_ups_are_asked_at_once_as_money_service_answers() {
    use money_service::adapter::web::{
        LARGEST_PAGE_OF_NEW_ENTRIES, TOP_UPS_ASKED_AT_ONCE as ANSWERED,
    };
    assert_eq!(TOP_UPS_ASKED_AT_ONCE, ANSWERED);
    assert_eq!(
        i64::try_from(ENTRIES_WALKED_AT_ONCE).unwrap(),
        LARGEST_PAGE_OF_NEW_ENTRIES
    );
    let postgres = Postgres::start().await;
    let money = MoneyLedger::start(&postgres).await;
    let mut ids: Vec<String> = (0..TOP_UPS_ASKED_AT_ONCE)
        .map(|_| Uuid::new_v4().to_string())
        .collect();

    let read = money.ledger.records(&ids).await.unwrap();
    assert_eq!(read.top_ups.len(), TOP_UPS_ASKED_AT_ONCE);
    let alive = money.ledger.records(&ids[..1]).await.unwrap();
    assert_eq!(alive.top_ups[&ids[0]], Records::Nothing);

    ids.push(Uuid::new_v4().to_string());
    assert!(money.ledger.records(&ids).await.is_err());
    assert!(money.ledger.entries_named(&ids).await.is_err());
    assert!(money.ledger.entries_named(&ids[..200]).await.is_ok());
    let too_large = Walk {
        after: None,
        until: None,
        size: ENTRIES_WALKED_AT_ONCE + 1,
    };
    assert!(money.ledger.new_entries(&too_large).await.is_err());
}
