use jaypay_common::event::Envelope;
use jaypay_common::flow::{FlowOutcome, FlowStepEvent};
use serde_json::{Value, json};
use time::macros::datetime;

const ENVELOPE: &str = include_str!("../../../../docs/events/schemas/envelope.json");
const FLOW_STEP: &str = include_str!("../../../../docs/events/schemas/flow-step.v1.json");

fn refusals(schema: &str, record: &Value) -> Vec<String> {
    let schema: Value = serde_json::from_str(schema).unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .iter_errors(record)
        .map(|refusal| refusal.to_string())
        .collect()
}

fn step(outcome: FlowOutcome, reason: Option<&'static str>, member: Option<&str>) -> FlowStepEvent {
    FlowStepEvent {
        flow_type: "RECHARGE",
        flow_id: "recharge-7".to_owned(),
        step: "RECHARGE_REQUESTED",
        service: "money-service",
        outcome,
        reason,
        occurred_at: datetime!(2026-12-08 01:00:00.5 UTC),
        membership_id: member.map(str::to_owned),
        amount: member.map(|_| 3000),
    }
}

#[test]
fn every_step_a_service_writes_fits_the_schema_of_a_flow_step() {
    for written in [
        step(FlowOutcome::Succeeded, None, Some("42")),
        step(FlowOutcome::InProgress, None, None),
        step(FlowOutcome::Failed, Some("BANK_REFUSED"), Some("42")),
    ] {
        let record = serde_json::to_value(&written).unwrap();
        assert_eq!(
            refusals(FLOW_STEP, &record),
            Vec::<String>::new(),
            "{record}"
        );
    }
}

#[test]
fn a_step_without_its_flow_or_with_an_outcome_nobody_knows_is_refused_by_the_schema() {
    let mut record = serde_json::to_value(step(FlowOutcome::Succeeded, None, None)).unwrap();
    record.as_object_mut().unwrap().remove("flowId");
    record["outcome"] = json!("MAYBE");

    assert_eq!(refusals(FLOW_STEP, &record).len(), 2);
}

#[test]
fn the_envelope_the_library_writes_fits_its_schema_and_one_without_a_version_does_not() {
    let envelope = Envelope::new(
        "0b0e7d3c-5a55-4e0f-9d53-0d2f6f0c1a11",
        "flow.step",
        1,
        datetime!(2026-12-08 01:00:00 UTC),
        None,
        "recharge-7",
        &step(FlowOutcome::Succeeded, None, None),
    )
    .unwrap();
    let mut record = serde_json::to_value(&envelope).unwrap();

    assert_eq!(refusals(ENVELOPE, &record), Vec::<String>::new());
    record.as_object_mut().unwrap().remove("version");
    assert_eq!(refusals(ENVELOPE, &record).len(), 1);
}
