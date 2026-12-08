use axum::http::{HeaderMap, header::CONTENT_TYPE};
use jaypay_common::body::{self, BodyRefused, Sent, Whole};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    #[serde(default)]
    member_id: Sent<String>,
    #[serde(default)]
    amount: Sent<Whole>,
    #[serde(default)]
    valid: Sent<bool>,
    #[serde(default)]
    ids: Sent<Vec<String>>,
}

fn json() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, "application/json".parse().unwrap());
    headers
}

fn asked(text: &str) -> Asked {
    match body::read(&json(), text.as_bytes()) {
        Ok(asked) => asked,
        Err(_) => panic!("{text}"),
    }
}

#[test]
fn a_body_that_is_not_json_or_not_an_object_is_refused_whole() {
    let plain = HeaderMap::new();
    assert!(matches!(
        body::read::<Asked>(&plain, b"{}"),
        Err(BodyRefused::NotJson)
    ));
    for unreadable in [
        "",
        "[]",
        r#"["7", 1, true, []]"#,
        "7",
        "{",
        r#"{"memberId":"7""#,
        r#"{"amount":1e400}"#,
    ] {
        assert!(
            matches!(
                body::read::<Asked>(&json(), unreadable.as_bytes()),
                Err(BodyRefused::Unreadable)
            ),
            "{unreadable}"
        );
    }
    let mut vendor = HeaderMap::new();
    vendor.insert(
        CONTENT_TYPE,
        "application/vnd.jaypay+json; charset=utf-8"
            .parse()
            .unwrap(),
    );
    assert!(body::read::<Asked>(&vendor, b"{}").is_ok());
}

#[test]
fn a_field_tells_not_sent_from_null_and_ignores_a_field_it_does_not_name() {
    let nothing = asked(r#"{"other":1}"#);
    assert!(!nothing.member_id.was_sent());
    assert_eq!(nothing.member_id.read().ok(), Some(None));

    let null = asked(r#"{"memberId":null}"#);
    assert!(null.member_id.was_sent());
    assert_eq!(null.member_id.read().ok(), Some(None));

    let sent = asked(r#"{"memberId":"7"}"#);
    assert_eq!(sent.member_id.read().ok(), Some(Some("7".to_owned())));
}

#[test]
fn a_text_is_a_json_string_and_nothing_else() {
    for refused in ["7", "1.5", "true", "{}", "[]"] {
        let wrong = asked(&format!(r#"{{"memberId":{refused}}}"#));
        assert!(wrong.member_id.read().is_err(), "{refused}");
    }
}

#[test]
fn an_amount_is_a_json_integer_and_nothing_else() {
    let whole = |text: &str| {
        asked(&format!(r#"{{"amount":{text}}}"#))
            .amount
            .read()
            .map(|amount| amount.and_then(|amount| amount.up_to(10_000_000)))
            .ok()
    };
    assert_eq!(whole("100"), Some(Some(100)));
    assert_eq!(whole("10000000"), Some(Some(10_000_000)));
    for outside in ["0", "-1", "10000001", "1.0", "1.5", "1e3", "-0"] {
        assert_eq!(whole(outside), Some(None), "{outside}");
    }
    for unreadable in [r#""100""#, r#""1e3""#, "true", "[]", "{}"] {
        assert_eq!(whole(unreadable), None, "{unreadable}");
    }
    let zero = asked(r#"{"amount":0}"#).amount.read().ok().flatten();
    assert_eq!(zero.and_then(|amount| amount.from_zero_up_to(5)), Some(0));
    let over = asked(r#"{"amount":6}"#).amount.read().ok().flatten();
    assert_eq!(over.and_then(|amount| amount.from_zero_up_to(5)), None);
}

#[test]
fn a_flag_is_true_or_false_and_nothing_else() {
    assert_eq!(
        asked(r#"{"valid":true}"#).valid.read().ok(),
        Some(Some(true))
    );
    assert_eq!(
        asked(r#"{"valid":false}"#).valid.read().ok(),
        Some(Some(false))
    );
    assert_eq!(asked(r#"{}"#).valid.read().ok(), Some(None));
    for refused in [r#""true""#, r#""True""#, "1", "0", r#""""#] {
        assert!(
            asked(&format!(r#"{{"valid":{refused}}}"#))
                .valid
                .read()
                .is_err(),
            "{refused}"
        );
    }
}

#[test]
fn a_list_of_texts_holds_only_json_strings() {
    assert_eq!(
        asked(r#"{"ids":["7","8"]}"#).ids.read().ok(),
        Some(Some(vec!["7".to_owned(), "8".to_owned()]))
    );
    assert_eq!(asked(r#"{"ids":[]}"#).ids.read().ok(), Some(Some(vec![])));
    assert_eq!(asked(r#"{"ids":null}"#).ids.read().ok(), Some(None));
    for refused in [r#""7""#, "7", "[7]", "[null]", "[[]]", "{}"] {
        assert!(
            asked(&format!(r#"{{"ids":{refused}}}"#))
                .ids
                .read()
                .is_err(),
            "{refused}"
        );
    }
}
