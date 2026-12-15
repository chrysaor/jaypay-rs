use jaypay_common::event::Envelope;
use money_service::{adapter::facts::EntryPosted as Written, domain::Entry};
use serde_json::{Value, json};
use time::macros::datetime;
use uuid::Uuid;
use wallet_service::adapter::{
    entries::{KIND, NEWEST_VERSION, entry_posted},
    top_up::{Posted, TopUpFact},
};

const AMOUNT: i64 = 7000;

fn written(entry: &Entry) -> Written {
    Written::of(entry, datetime!(2026-12-16 01:00:00.5 UTC))
}

fn record(entry: &Entry) -> (Uuid, Vec<u8>) {
    let id = Uuid::new_v4();
    let envelope = written(entry).envelope(&id.to_string()).unwrap();
    (id, serde_json::to_vec(&envelope).unwrap())
}

fn read(entry: &Entry) -> Option<TopUpFact> {
    let (id, value) = record(entry);
    let (read_id, posted) = entry_posted(Some(&value)).unwrap();
    assert_eq!(read_id, id);
    assert_eq!(posted.entry_key, entry.key());
    posted.top_up_fact()
}

fn fact(posted: Posted, member: Option<&str>) -> Option<TopUpFact> {
    Some(TopUpFact {
        request_id: "r-1".to_owned(),
        posted,
        member: member.map(str::to_owned),
        amount: AMOUNT,
    })
}

#[test]
fn the_credit_of_a_top_up_money_service_writes_is_the_credit_of_that_top_up() {
    assert_eq!(
        read(&Entry::bank_to_wallet("r-1", "42", AMOUNT)),
        fact(Posted::Credit, Some("42"))
    );
}

#[test]
fn a_hold_and_a_release_money_service_writes_under_either_key_name_their_top_up() {
    for (entry, posted) in [
        (Entry::recharge_held("r-1", AMOUNT), Posted::Hold),
        (
            Entry::recharge_held_by_the_release_before("r-1", AMOUNT),
            Posted::Hold,
        ),
        (Entry::recharge_released("r-1", AMOUNT), Posted::Release),
        (
            Entry::recharge_released_by_the_release_before("r-1", AMOUNT),
            Posted::Release,
        ),
    ] {
        assert_eq!(read(&entry), fact(posted, None), "{}", entry.key());
    }
}

#[test]
fn a_direct_top_up_money_service_writes_is_no_fact_of_a_top_up_of_wallet_service() {
    assert_eq!(read(&Entry::direct_top_up("r-1", "42", AMOUNT)), None);
}

#[test]
fn a_field_that_was_added_is_ignored_and_a_version_after_the_newest_is_not_read() {
    let id = Uuid::new_v4();
    let mut payload =
        serde_json::to_value(written(&Entry::bank_to_wallet("r-1", "42", AMOUNT))).unwrap();
    payload["addedLater"] = json!("x");
    let envelope = |version| {
        serde_json::to_vec(
            &Envelope::new(
                &id.to_string(),
                KIND,
                version,
                datetime!(2026-12-16 01:00:00.5 UTC),
                None,
                "r-1",
                &payload,
            )
            .unwrap(),
        )
        .unwrap()
    };

    let (read_id, posted) = entry_posted(Some(&envelope(NEWEST_VERSION))).unwrap();
    assert_eq!(read_id, id);
    assert_eq!(posted.top_up_fact(), fact(Posted::Credit, Some("42")));
    assert!(entry_posted(Some(&envelope(NEWEST_VERSION + 1))).is_err());
    assert!(entry_posted(Some(b"not json")).is_err());
    assert!(entry_posted(Some(&serde_json::to_vec(&Value::Null).unwrap())).is_err());
}
