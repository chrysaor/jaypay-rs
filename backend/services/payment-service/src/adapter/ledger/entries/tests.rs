use serde_json::json;

use super::*;

const ASKED: Walk<'static> = Walk {
    after: Some("100"),
    until: Some("900"),
    size: 3,
};

fn entry(key: &str, posting_xid: &str) -> Value {
    json!({
        "entryKey": key, "postingXid": posting_xid, "recordedAt": "2026-12-23T00:00:00Z",
        "lines": [{"accountType": "WALLET", "accountOwner": "7", "currency": "KRW", "amount": 300}],
        "lineCount": 2,
    })
}

fn page() -> Value {
    json!({
        "entries": [entry("payment-1-decrease", "100"), entry("payment-2-decrease", "205")],
        "ofAnotherFlow": 1, "after": "100", "until": "900", "next": "205.7061", "read": 3,
        "counted": 3, "countedOfPayments": 2, "watermark": "1000", "incarnation": "one",
        "entriesWithoutATransactionId": false,
    })
}

fn answered(status: StatusCode, body: &Value, asked: &Walk<'_>) -> Result<EntriesRead, NotWalked> {
    told(
        &RawReply {
            status,
            body: body.to_string().into_bytes(),
        },
        asked,
    )
}

fn changed(changes: &[(&str, Value)]) -> Value {
    let mut page = page();
    for (field, value) in changes {
        page[*field] = value.clone();
    }
    page
}

fn wrong(page: &Value, asked: &Walk<'_>) -> String {
    match answered(StatusCode::OK, page, asked) {
        Err(NotWalked::Wrong(why)) => why,
        other => panic!("{page} gave {other:?}"),
    }
}

#[test]
fn a_page_that_answers_what_was_asked_is_read_with_the_place_to_go_on_from() {
    let read = answered(StatusCode::OK, &page(), &ASKED).unwrap();
    assert_eq!(read.read, 3);
    assert_eq!(read.until, "900");
    assert_eq!(read.next.as_deref(), Some("205.7061"));
    assert_eq!(read.incarnation.as_deref(), Some("one"));
    let keys: Vec<(&str, u64)> = read
        .entries
        .iter()
        .map(|entry| (entry.key.as_str(), entry.posting_xid))
        .collect();
    assert_eq!(
        keys,
        [("payment-1-decrease", 100), ("payment-2-decrease", 205)]
    );
    assert!(
        read.entries[0]
            .shown
            .contains("transaction 100, recorded 2026-12-23")
    );
    assert!(read.entries[0].shown.contains("2 lines, [{"));
}

#[test]
fn the_first_page_of_a_walk_takes_the_bound_the_ledger_tells() {
    let first = changed(&[
        ("after", Value::Null),
        ("next", Value::Null),
        ("entries", json!([])),
        ("read", json!(0)),
        ("counted", json!(0)),
        ("countedOfPayments", json!(0)),
        ("ofAnotherFlow", json!(0)),
        ("incarnation", Value::Null),
        ("entriesWithoutATransactionId", json!(true)),
    ]);
    let asked = Walk {
        after: None,
        until: None,
        size: 3,
    };
    let read = answered(StatusCode::OK, &first, &asked).unwrap();
    assert_eq!((read.until.as_str(), read.next), ("900", None));
    assert_eq!(read.incarnation, None);
    assert!(read.some_have_no_transaction_id);
}

#[test]
fn a_page_that_does_not_answer_what_was_asked_is_refused() {
    for changes in [
        vec![("after", json!("101"))],
        vec![("after", Value::Null)],
        vec![("until", json!("901"))],
        vec![("watermark", json!("899"))],
        vec![("watermark", json!("many"))],
        vec![("counted", json!(4))],
        vec![("read", json!(2)), ("counted", json!(2))],
        vec![("next", Value::Null)],
        vec![("next", json!("100"))],
        vec![("next", json!("205"))],
        vec![("next", json!("204.7061"))],
        vec![("next", json!("900.7061"))],
        vec![("next", json!("0205.7061"))],
        vec![("countedOfPayments", json!(3))],
        vec![("ofAnotherFlow", json!(2))],
        vec![("entries", json!([entry("payment-1-decrease", "100")]))],
        vec![(
            "entries",
            json!([
                entry("payment-1-decrease", "100"),
                entry("payment-1-decrease", "205")
            ]),
        )],
        vec![(
            "entries",
            json!([
                entry("payment-2-decrease", "205"),
                entry("payment-1-decrease", "100")
            ]),
        )],
        vec![(
            "entries",
            json!([
                entry("payment-1-decrease", "99"),
                entry("payment-2-decrease", "205")
            ]),
        )],
        vec![
            (
                "entries",
                json!([
                    entry("payment-1-decrease", "100"),
                    entry("payment-2-decrease", "900")
                ]),
            ),
            ("next", json!("900.7061")),
        ],
        vec![(
            "entries",
            json!([
                entry("payment-1-decrease", "100"),
                entry("payment-2-decrease", "x")
            ]),
        )],
    ] {
        wrong(&changed(&changes), &ASKED);
    }
}

#[test]
fn transaction_ids_are_compared_as_numbers() {
    let asked = Walk {
        after: Some("99"),
        until: Some("1000"),
        size: 3,
    };
    let answer = changed(&[
        ("after", json!("99")),
        ("until", json!("1000")),
        (
            "entries",
            json!([
                entry("payment-9-decrease", "99"),
                entry("payment-1-decrease", "100")
            ]),
        ),
        ("next", json!("100.7061")),
    ]);
    assert!(answered(StatusCode::OK, &answer, &asked).is_ok());
}

#[test]
fn a_page_cannot_give_back_the_place_it_was_asked_from() {
    let place = "205.7061";
    let answer = changed(&[
        ("after", json!(place)),
        ("entries", json!([])),
        ("countedOfPayments", json!(0)),
    ]);
    wrong(
        &answer,
        &Walk {
            after: Some(place),
            ..ASKED
        },
    );
}

#[test]
fn only_the_code_of_the_ledger_says_that_it_went_back() {
    let refusal = |error: &str| json!({ "error": error, "message": "no page" });
    let conflict = |error: &str| answered(StatusCode::CONFLICT, &refusal(error), &ASKED);
    assert!(matches!(
        conflict("LEDGER_WENT_BACK"),
        Err(NotWalked::WentBack)
    ));
    assert!(matches!(
        conflict("ANOTHER"),
        Err(NotWalked::NotAnswered(_))
    ));
    for status in [StatusCode::NOT_FOUND, StatusCode::SERVICE_UNAVAILABLE] {
        let answer = answered(status, &refusal("LEDGER_WENT_BACK"), &ASKED);
        assert!(matches!(answer, Err(NotWalked::NotAnswered(_))));
    }
}

#[test]
fn a_page_without_a_field_that_may_be_null_is_not_an_answer() {
    for field in ["after", "next", "incarnation", "watermark"] {
        let mut page = page();
        page.as_object_mut().unwrap().remove(field);
        assert!(
            matches!(
                answered(StatusCode::OK, &page, &ASKED),
                Err(NotWalked::NotAnswered(_))
            ),
            "{field}"
        );
    }
}
