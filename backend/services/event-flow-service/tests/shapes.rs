use event_flow_service::adapter::kafka::{KIND, NEWEST_VERSION, reported};
use jaypay_common::event::Envelope;
use jaypay_common::flow::{FlowOutcome, FlowStepEvent};
use serde_json::{Value, json};
use time::macros::datetime;
use uuid::Uuid;

fn written() -> FlowStepEvent {
    FlowStepEvent {
        flow_type: "RECHARGE",
        flow_id: "recharge-7".to_owned(),
        step: "RECHARGE_REQUESTED",
        service: "money-service",
        outcome: FlowOutcome::Succeeded,
        reason: None,
        occurred_at: datetime!(2026-12-08 01:00:00.5 UTC),
        membership_id: Some("42".to_owned()),
        amount: Some(3000),
    }
}

fn enveloped(version: u32, payload: &Value) -> Vec<u8> {
    let envelope = Envelope::new(
        &Uuid::new_v4().to_string(),
        KIND,
        version,
        datetime!(2026-12-08 01:00:00.5 UTC),
        Some("recharge-7"),
        "recharge-7",
        payload,
    )
    .unwrap();
    serde_json::to_vec(&envelope).unwrap()
}

#[test]
fn what_a_service_writes_today_for_a_step_is_a_step() {
    let flat = serde_json::to_vec(&written()).unwrap();

    assert!(reported(Some(&flat)).is_ok());
}

#[test]
fn what_a_service_writes_in_an_envelope_is_the_same_step() {
    let record = enveloped(1, &serde_json::to_value(written()).unwrap());

    assert!(reported(Some(&record)).is_ok());
}

#[test]
fn a_field_added_to_the_payload_is_ignored_and_a_version_after_the_newest_is_refused() {
    let mut more = serde_json::to_value(written()).unwrap();
    more["currency"] = json!("KRW");

    assert!(reported(Some(&enveloped(NEWEST_VERSION, &more))).is_ok());
    assert_eq!(
        reported(Some(&enveloped(NEWEST_VERSION + 1, &more))).unwrap_err(),
        format!(
            "The record has version {} of flow.step, and this reader knows 1 to {NEWEST_VERSION}",
            NEWEST_VERSION + 1
        )
    );
}
