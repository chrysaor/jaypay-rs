use jaypay_common::instant::{text, text_in_millis};
use money_service::adapter::{
    facts::{EntryPosted, PostedLine},
    recharge::WalletRecharged,
};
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

const LEDGER_ENTRY_POSTED: &str =
    include_str!("../../../../docs/events/schemas/ledger-entry-posted.v1.json");
const ENVELOPE: &str = include_str!("../../../../docs/events/schemas/envelope.json");

fn refused_by(schema: &str, record: &Value) -> Vec<String> {
    let schema: Value = serde_json::from_str(schema).unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .iter_errors(record)
        .map(|refusal| refusal.to_string())
        .collect()
}

fn posted() -> EntryPosted {
    EntryPosted {
        entry_key: "payment-7".to_owned(),
        posted_at: text(datetime!(2026-12-12 01:00:00.123456 UTC)),
        lines: vec![
            PostedLine {
                account_type: "WALLET".to_owned(),
                account_owner: "42".to_owned(),
                currency: "KRW".to_owned(),
                amount: 3000,
            },
            PostedLine {
                account_type: "FEE_REVENUE".to_owned(),
                account_owner: String::new(),
                currency: "KRW".to_owned(),
                amount: -3000,
            },
        ],
    }
}

#[test]
fn the_fact_of_a_posted_entry_and_its_envelope_fit_their_schemas() {
    let fact = posted();
    let envelope = serde_json::to_value(
        fact.envelope("0b0e7d3c-5a55-4e0f-9d53-0d2f6f0c1a11")
            .unwrap(),
    )
    .unwrap();

    assert_eq!(
        refused_by(LEDGER_ENTRY_POSTED, &serde_json::to_value(&fact).unwrap()),
        Vec::<String>::new()
    );
    assert_eq!(refused_by(ENVELOPE, &envelope), Vec::<String>::new());
    assert_eq!(envelope["type"], "ledger.entry-posted");
    assert_eq!(envelope["subject"], "payment-7");
}

#[test]
fn a_fact_with_one_line_or_a_line_of_no_amount_is_refused_by_the_schema() {
    let mut record = serde_json::to_value(posted()).unwrap();
    record["lines"][1]["amount"] = json!(0);
    assert_eq!(refused_by(LEDGER_ENTRY_POSTED, &record).len(), 1);

    record["lines"].as_array_mut().unwrap().pop();
    assert_eq!(refused_by(LEDGER_ENTRY_POSTED, &record).len(), 1);
}
