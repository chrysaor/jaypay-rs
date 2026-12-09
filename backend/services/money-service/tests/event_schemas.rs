use jaypay_common::instant::text_in_millis;
use money_service::adapter::recharge::WalletRecharged;
use serde_json::{Value, json};
use time::macros::datetime;

const WALLET_RECHARGED: &str =
    include_str!("../../../../docs/events/schemas/wallet-recharged.v1.json");

fn refusals(record: &Value) -> Vec<String> {
    let schema: Value = serde_json::from_str(WALLET_RECHARGED).unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .iter_errors(record)
        .map(|refusal| refusal.to_string())
        .collect()
}

fn written() -> Value {
    serde_json::to_value(WalletRecharged {
        recharging_request_id: "recharge-7".to_owned(),
        membership_id: "42".to_owned(),
        amount: 3000,
        recharged_at: text_in_millis(datetime!(2026-12-08 01:00:00 UTC)),
        message_id: None,
    })
    .unwrap()
}

#[test]
fn the_top_up_money_service_writes_fits_the_schema_with_and_without_its_message_id() {
    let mut record = written();
    assert_eq!(refusals(&record), Vec::<String>::new());

    record["messageId"] = json!("0b0e7d3c-5a55-4e0f-9d53-0d2f6f0c1a11");
    assert_eq!(refusals(&record), Vec::<String>::new());
}

#[test]
fn a_top_up_without_its_member_or_with_an_amount_as_text_is_refused_by_the_schema() {
    let mut record = written();
    record.as_object_mut().unwrap().remove("membershipId");
    record["amount"] = json!("3000");

    assert_eq!(refusals(&record).len(), 2);
}
