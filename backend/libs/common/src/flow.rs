use std::collections::HashMap;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Serialize, Serializer};
use tokio::sync::mpsc;
use tracing::warn;

use crate::{
    consumer::{Consumer, Handler, Subscription},
    database::Database,
    metrics::Metrics,
    producer::Producer,
    trace_context,
};

pub const TOPIC: &str = "jaypay.flow.events";
const WAITING_STEPS: usize = 1024;

pub type Trace = HashMap<String, String>;
pub type WaitingSteps = mpsc::Receiver<(FlowStepEvent, Trace)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FlowOutcome {
    InProgress,
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowStepEvent {
    pub flow_type: &'static str,
    pub flow_id: String,
    pub step: &'static str,
    pub service: &'static str,
    pub outcome: FlowOutcome,
    pub reason: Option<&'static str>,
    #[serde(serialize_with = "instant")]
    pub occurred_at: DateTime<Utc>,
    pub membership_id: Option<String>,
    pub amount: Option<i64>,
}

fn instant<S: Serializer>(at: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&at.to_rfc3339_opts(SecondsFormat::AutoSi, true))
}

#[derive(Clone)]
pub struct FlowEvents {
    steps: mpsc::Sender<(FlowStepEvent, Trace)>,
}

impl FlowEvents {
    pub fn start(bootstrap_servers: &str, metrics: &Metrics) -> Self {
        let (events, waiting) = Self::waiting();
        tokio::spawn(send_in_order(
            Producer::new(bootstrap_servers, TOPIC, metrics),
            waiting,
        ));
        events
    }

    pub fn waiting() -> (Self, WaitingSteps) {
        let (steps, waiting) = mpsc::channel(WAITING_STEPS);
        (Self { steps }, waiting)
    }

    pub fn publish(&self, event: FlowStepEvent) {
        if let Err(failure) = self.steps.try_send((event, trace_context::carried())) {
            let (event, _) = match failure {
                mpsc::error::TrySendError::Full(step) | mpsc::error::TrySendError::Closed(step) => {
                    step
                }
            };
            warn!(
                step = event.step,
                flow_id = %event.flow_id,
                "Could not publish a flow step, because {WAITING_STEPS} steps wait for Kafka"
            );
        }
    }
}

pub fn consume_steps<H: Handler>(
    group: &'static str,
    bootstrap_servers: &str,
    database: Database,
    metrics: &Metrics,
    handler: H,
) -> Consumer {
    Consumer::start(
        Subscription::new(group, TOPIC, bootstrap_servers),
        database,
        metrics,
        handler,
    )
}

async fn send_in_order(producer: Producer, mut waiting: mpsc::Receiver<(FlowStepEvent, Trace)>) {
    while let Some((event, trace)) = waiting.recv().await {
        let value = serde_json::to_vec(&event).expect("a flow step is JSON");
        if let Err(failure) = producer
            .send(event.flow_id.as_bytes(), value, event.occurred_at, &trace)
            .await
        {
            warn!(step = event.step, flow_id = %event.flow_id, error = %failure, "Could not publish a flow step");
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn writes_the_fields_the_java_record_writes_with_nulls_and_an_iso_instant() {
        let event = FlowStepEvent {
            flow_type: "REMITTANCE",
            flow_id: "r-1".into(),
            step: "REMITTANCE_REQUESTED",
            service: "remittance-service",
            outcome: FlowOutcome::Succeeded,
            reason: None,
            occurred_at: Utc.timestamp_opt(1_780_000_000, 120_000_000).unwrap(),
            membership_id: Some("7".into()),
            amount: Some(3000),
        };

        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"flowType":"REMITTANCE","flowId":"r-1","step":"REMITTANCE_REQUESTED","service":"remittance-service","outcome":"SUCCEEDED","reason":null,"occurredAt":"2026-05-28T20:26:40.120Z","membershipId":"7","amount":3000}"#
        );
    }
}
