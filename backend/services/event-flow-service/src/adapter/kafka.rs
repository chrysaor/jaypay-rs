use std::sync::Arc;

use chrono::{DateTime, Utc};
use jaypay_common::consumer::{Handler, Retry};
use serde::Deserialize;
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
            occurred_at: DateTime::parse_from_rfc3339(self.occurred_at.as_deref()?)
                .ok()?
                .with_timezone(&Utc),
            membership_id: self.membership_id,
            amount: self.amount,
        };
        ReportedStep::new(flow, step)
    }
}

pub fn reported(value: Option<&[u8]>) -> Option<ReportedStep> {
    let record = match serde_json::from_slice::<FlowStepRecord>(value.unwrap_or_default()) {
        Ok(record) => record,
        Err(failure) => {
            warn!(error = %failure, "Skipped a flow record that is not a flow step");
            return None;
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
            "Skipped a flow step without a known flow, a step of that flow, a service, an outcome or a time, or with a value longer than its column"
        );
    }
    reported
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
    async fn handle(&self, value: Option<&[u8]>) -> Result<(), Retry> {
        let Some(reported) = reported(value) else {
            return Ok(());
        };
        match self.flows.record(&reported).await {
            Ok(()) | Err(StoreFailed::Invalid) => Ok(()),
            Err(StoreFailed::Unavailable) => Err(Retry),
        }
    }
}
