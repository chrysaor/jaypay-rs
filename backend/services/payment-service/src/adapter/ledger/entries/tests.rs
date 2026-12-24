use serde_json::json;

use super::*;

const ASKED: Walk<'static> = Walk {
    after: Some("100"),
    until: Some("900"),
    size: 4,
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
        "refundEntries": [entry("refund:1:3", "150")],
        "ofAnotherFlow": 1, "after": "100", "until": "900", "next": "205.7061", "read": 4,
        "counted": 4, "countedOfPayments": 2, "countedOfRefunds": 1, "watermark": "1000", "incarnation": "one",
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
    assert_eq!(read.read, 4);
    assert_eq!(read.until, "900");
    assert_eq!(read.next.as_deref(), Some("205.7061"));
    assert_eq!(read.incarnation.as_deref(), Some("one"));
    let keys = |entries: &[EntryRead]| -> Vec<(String, u64)> {
        entries
            .iter()
            .map(|entry| (entry.key.clone(), entry.posting_xid))
            .collect()
    };
    assert_eq!(
        keys(&read.of_payments),
        [
            ("payment-1-decrease".to_owned(), 100),
            ("payment-2-decrease".to_owned(), 205)
        ]
    );
    assert_eq!(keys(&read.of_refunds), [("refund:1:3".to_owned(), 150)]);
    assert!(
        read.of_payments[0]
            .shown
            .contains("transaction 100, recorded 2026-12-23")
    );
    assert!(read.of_payments[0].shown.contains("2 lines, [{"));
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
        ("refundEntries", json!([])),
        ("countedOfRefunds", json!(0)),
        ("ofAnotherFlow", json!(0)),
        ("incarnation", Value::Null),
        ("entriesWithoutATransactionId", json!(true)),
    ]);
    let asked = Walk {
        after: None,
        until: None,
        size: 4,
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
        vec![("counted", json!(5))],
        vec![("read", json!(3)), ("counted", json!(3))],
        vec![("next", Value::Null)],
        vec![("next", json!("100"))],
        vec![("next", json!("205"))],
        vec![("next", json!("204.7061"))],
        vec![("next", json!("900.7061"))],
        vec![("next", json!("0205.7061"))],
        vec![("countedOfPayments", json!(3))],
        vec![("ofAnotherFlow", json!(2))],
        vec![("countedOfRefunds", json!(0))],
        vec![("countedOfRefunds", json!(2))],
        vec![("refundEntries", json!([]))],
        vec![("refundEntries", json!([entry("payment-1-decrease", "150")]))],
        vec![("refundEntries", json!([entry("refund:1:3", "99")]))],
        vec![("refundEntries", json!([entry("refund:1:3", "900")]))],
        vec![("refundEntries", json!([entry("refund:1:3", "206")]))],
        vec![("refundEntries", json!([entry("refund:1:3", "x")]))],
        vec![
            (
                "refundEntries",
                json!([entry("refund:1:3", "150"), entry("refund:1:3", "150")]),
            ),
            ("countedOfRefunds", json!(2)),
            ("ofAnotherFlow", json!(0)),
        ],
        vec![
            (
                "refundEntries",
                json!([entry("refund:1:4", "151"), entry("refund:1:3", "150")]),
            ),
            ("countedOfRefunds", json!(2)),
            ("ofAnotherFlow", json!(0)),
        ],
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
        size: 4,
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
        ("refundEntries", json!([entry("refund:1:3", "100")])),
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
        ("refundEntries", json!([])),
        ("countedOfRefunds", json!(0)),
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
fn a_page_without_a_field_is_not_an_answer() {
    for field in [
        "after",
        "next",
        "incarnation",
        "watermark",
        "refundEntries",
        "countedOfRefunds",
    ] {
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
