use jaypay_common::event::Envelope;
use jaypay_common::instant::text_in_millis;
use money_query_service::adapter::kafka::{KIND, NEWEST_VERSION, recharge};
use money_service::adapter::recharge::WalletRecharged;
use serde_json::{Value, json};
use time::macros::datetime;
use uuid::Uuid;

fn written() -> WalletRecharged {
    WalletRecharged {
        recharging_request_id: "recharge-7".to_owned(),
        membership_id: "42".to_owned(),
        amount: 3000,
        recharged_at: text_in_millis(datetime!(2026-12-08 01:00:00.5 UTC)),
        message_id: None,
    }
}

fn enveloped(version: u32, payload: &Value) -> (Uuid, Vec<u8>) {
    let id = Uuid::new_v4();
    let envelope = Envelope::new(
        &id.to_string(),
        KIND,
        version,
        datetime!(2026-12-08 01:00:00.5 UTC),
        Some("recharge-7"),
        "42",
        payload,
    )
    .unwrap();
    (id, serde_json::to_vec(&envelope).unwrap())
}

#[test]
fn what_money_service_writes_today_with_its_message_id_beside_the_fields_is_a_recharge() {
    let id = Uuid::new_v4();
    let mut flat = serde_json::to_value(written()).unwrap();
    flat["messageId"] = json!(id.to_string());

    let recharge = recharge(Some(&serde_json::to_vec(&flat).unwrap())).unwrap();

    assert_eq!(recharge.message_id, id);
    assert_eq!(recharge.recharging_request_id, "recharge-7");
    assert_eq!(recharge.membership_id, "42");
    assert_eq!(recharge.amount, 3000);
    assert_eq!(recharge.recharged_at, datetime!(2026-12-08 01:00:00.5 UTC));
}

#[test]
fn what_money_service_writes_in_an_envelope_is_the_same_recharge_with_the_id_of_the_envelope() {
    let (id, record) = enveloped(1, &serde_json::to_value(written()).unwrap());

    let recharge = recharge(Some(&record)).unwrap();

    assert_eq!(recharge.message_id, id);
    assert_eq!(recharge.recharging_request_id, "recharge-7");
    assert_eq!(recharge.membership_id, "42");
    assert_eq!(recharge.amount, 3000);
}

#[test]
fn a_field_added_to_the_payload_is_ignored_and_a_version_after_the_newest_is_refused() {
    let mut more = serde_json::to_value(written()).unwrap();
    more["currency"] = json!("KRW");
    let (_, added) = enveloped(NEWEST_VERSION, &more);
    let (_, newer) = enveloped(NEWEST_VERSION + 1, &more);

    assert!(recharge(Some(&added)).is_ok());
    assert_eq!(
        recharge(Some(&newer)).unwrap_err(),
        format!(
            "The record has version {} of wallet.recharged, and this reader knows 1 to {NEWEST_VERSION}",
            NEWEST_VERSION + 1
        )
    );
}
