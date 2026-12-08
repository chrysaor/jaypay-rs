use jaypay_common::consumer::{Handler, Refused};
use jaypay_common::instant::parse;
use serde::Deserialize;
use std::sync::Arc;
use tracing::warn;

use crate::{
    application::{FlowUseCases, StoreFailed},
    domain::{FlowRef, FlowStep, FlowType, Outcome, RecordedStep, ReportedStep},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FlowStepRecord {
    flow_type: Option<String>,
    flow_id: Option<String>,
    step: Option<String>,
    service: Option<String>,
    outcome: Option<String>,
    reason: Option<String>,
    occurred_at: Option<String>,
    membership_id: Option<String>,
    amount: Option<i64>,
}

impl FlowStepRecord {
    fn reported(self) -> Option<ReportedStep> {
        let flow_type = FlowType::parse(self.flow_type.as_deref()?)?;
        let flow = FlowRef::new(flow_type, self.flow_id.as_deref()?)?;
        let step = RecordedStep {
            step: FlowStep::parse(self.step.as_deref()?)?,
            service: self.service?,
            outcome: Outcome::parse(self.outcome.as_deref()?)?,
            reason: self.reason,
            occurred_at: parse(self.occurred_at.as_deref()?)?,
            membership_id: self.membership_id,
            amount: self.amount,
        };
        ReportedStep::new(flow, step)
    }
}

pub const NOT_A_FLOW_STEP: &str = "The record has no known flow, step of that flow, service, outcome or time, or a value longer than its column";
pub const REFUSED_BY_THE_DATABASE: &str = "PostgreSQL refuses a value of the record";

pub fn reported(value: Option<&[u8]>) -> Result<ReportedStep, String> {
    let record = match serde_json::from_slice::<FlowStepRecord>(value.unwrap_or_default()) {
        Ok(record) => record,
        Err(failure) => {
            warn!(error = %failure, "A flow record is not JSON of a flow step");
            return Err(format!("The record is not JSON of a flow step: {failure}"));
        }
    };
    let (flow_id, flow_type, step, service) = (
        record.flow_id.clone(),
        record.flow_type.clone(),
        record.step.clone(),
        record.service.clone(),
    );
    let reported = record.reported();
    if reported.is_none() {
        warn!(
            flow_id,
            flow_type,
            step,
            service,
            "A flow step has no known flow, step of that flow, service, outcome or time, or a value longer than its column"
        );
    }
    reported.ok_or_else(|| NOT_A_FLOW_STEP.to_owned())
}

pub struct FlowStepRecords<S> {
    flows: Arc<S>,
}

impl<S> FlowStepRecords<S> {
    pub fn new(flows: Arc<S>) -> Self {
        Self { flows }
    }
}

impl<S: FlowUseCases> Handler for FlowStepRecords<S> {
    async fn handle(&self, value: Option<&[u8]>) -> Result<(), Refused> {
        let reported = reported(value).map_err(Refused::Never)?;
        match self.flows.record(&reported).await {
            Ok(()) => Ok(()),
            Err(StoreFailed::Invalid) => Err(Refused::Never(REFUSED_BY_THE_DATABASE.to_owned())),
            Err(StoreFailed::Unavailable) => Err(Refused::Later),
        }
    }
}
