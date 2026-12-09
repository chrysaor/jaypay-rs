use jaypay_common::event::{Envelope, Event, read};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::macros::datetime;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Thing {
    thing_id: String,
    amount: i64,
}

fn thing() -> Thing {
    Thing {
        thing_id: "thing-7".to_owned(),
        amount: 3000,
    }
}

fn bytes(value: &serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

#[test]
fn an_envelope_is_written_with_its_seven_fields_and_read_back() {
    let id = "0b0e7d3c-5a55-4e0f-9d53-0d2f6f0c1a11";
    let envelope = Envelope::new(
        id,
        "thing.made",
        1,
        datetime!(2026-12-08 01:00:00.5 UTC),
        Some("flow-1"),
        "thing-7",
        &thing(),
    )
    .unwrap();
    let written = serde_json::to_value(&envelope).unwrap();

    assert_eq!(
        written,
        json!({
            "id": id,
            "type": "thing.made",
            "version": 1,
            "occurredAt": "2026-12-08T01:00:00.500Z",
            "flowId": "flow-1",
            "subject": "thing-7",
            "payload": {"thingId": "thing-7", "amount": 3000},
        })
    );
    let event = read(Some(&bytes(&written)), "thing.made", 1).unwrap();
    assert_eq!(event.id.as_deref(), Some(id));
    assert_eq!(event.version, Some(1));
    assert_eq!(event.payload::<Thing>().unwrap(), thing());
}

#[test]
fn a_record_without_an_envelope_is_read_as_its_own_payload() {
    let flat = json!({"thingId": "thing-7", "amount": 3000, "messageId": "m-1"});

    let event = read(Some(&bytes(&flat)), "thing.made", 1).unwrap();

    assert_eq!(
        event,
        Event {
            id: None,
            version: None,
            payload: flat
        }
    );
}

#[test]
fn a_field_the_reader_does_not_know_is_ignored_in_the_envelope_and_in_the_payload() {
    let written = json!({
        "id": "e-1", "type": "thing.made", "version": 1, "occurredAt": "2026-12-08T01:00:00Z",
        "flowId": null, "subject": "thing-7", "added": true,
        "payload": {"thingId": "thing-7", "amount": 3000, "colour": "red"},
    });

    let event = read(Some(&bytes(&written)), "thing.made", 1).unwrap();

    assert_eq!(event.payload::<Thing>().unwrap(), thing());
}

#[test]
fn a_version_the_reader_does_not_know_another_type_and_a_broken_envelope_are_refused_with_the_cause()
 {
    let envelope = |kind: &str, version: i64| {
        json!({
            "id": "e-1", "type": kind, "version": version, "occurredAt": "2026-12-08T01:00:00Z",
            "flowId": null, "subject": "thing-7", "payload": {},
        })
    };

    assert_eq!(
        read(Some(&bytes(&envelope("thing.made", 3))), "thing.made", 2),
        Err("The record has version 3 of thing.made, and this reader knows 1 to 2".to_owned())
    );
    assert!(read(Some(&bytes(&envelope("thing.made", 0))), "thing.made", 2).is_err());
    assert_eq!(
        read(Some(&bytes(&envelope("thing.sold", 1))), "thing.made", 2),
        Err("The record has the type thing.sold, and this reader takes thing.made".to_owned())
    );
    let broken = json!({"type": "thing.made", "version": 1, "payload": {}});
    assert!(
        read(Some(&bytes(&broken)), "thing.made", 1)
            .unwrap_err()
            .starts_with("The envelope of the record is not whole")
    );
    assert!(
        read(Some(b"not json"), "thing.made", 1)
            .unwrap_err()
            .starts_with("The record is not JSON")
    );
    assert_eq!(
        read(Some(b"[1]"), "thing.made", 1),
        Err("The record is JSON, but not an object".to_owned())
    );
    assert!(read(None, "thing.made", 1).is_err());
}

#[test]
fn a_payload_that_lacks_a_field_of_its_type_is_refused_when_it_is_taken() {
    let written = json!({
        "id": "e-1", "type": "thing.made", "version": 1, "occurredAt": "2026-12-08T01:00:00Z",
        "flowId": null, "subject": "thing-7", "payload": {"thingId": "thing-7"},
    });

    let event = read(Some(&bytes(&written)), "thing.made", 1).unwrap();

    assert!(
        event
            .payload::<Thing>()
            .unwrap_err()
            .starts_with("The payload does not have the shape of its type")
    );
}
