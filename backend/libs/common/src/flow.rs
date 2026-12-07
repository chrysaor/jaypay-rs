use std::collections::HashMap;

use serde::{Serialize, Serializer};
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tracing::warn;

use crate::{
    consumer::{Consumer, Handler, Subscription},
    database::Database,
    instant::text,
    metrics::Metrics,
    producer::Producer,
    trace_context,
};

pub const TOPIC: &str = "jaypay.flow.events";
const WAITING_STEPS: usize = 1024;
const QUEUE_FULL: &str = "queue_full";
const SENDER_STOPPED: &str = "sender_stopped";
const KAFKA: &str = "kafka";

pub type Trace = HashMap<String, String>;
pub type WaitingSteps = mpsc::Receiver<(FlowStepEvent, Trace)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FlowOutcome {
    InProgress,
    Succeeded,
    Failed,
}

impl FlowOutcome {
    fn name(self) -> &'static str {
        match self {
            Self::InProgress => "IN_PROGRESS",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    SameRequest,
    OtherContent,
}

impl Repeat {
    fn name(self) -> &'static str {
        match self {
            Self::SameRequest => "SAME_REQUEST",
            Self::OtherContent => "OTHER_CONTENT",
        }
    }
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
    pub occurred_at: OffsetDateTime,
    pub membership_id: Option<String>,
    pub amount: Option<i64>,
}

fn instant<S: Serializer>(at: &OffsetDateTime, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&text(*at))
}

#[derive(Clone)]
pub struct FlowEvents {
    steps: mpsc::Sender<(FlowStepEvent, Trace)>,
    metrics: Metrics,
}

impl FlowEvents {
    pub fn start(bootstrap_servers: &str, metrics: &Metrics) -> Self {
        let (events, waiting) = Self::queue(metrics);
        tokio::spawn(send_in_order(
            Producer::new(bootstrap_servers, TOPIC, metrics),
            waiting,
            metrics.clone(),
        ));
        events
    }

    pub fn waiting() -> (Self, WaitingSteps) {
        Self::queue(&Metrics::default())
    }

    pub fn waiting_on(metrics: &Metrics) -> (Self, WaitingSteps) {
        Self::queue(metrics)
    }

    pub fn repeated(&self, request: &'static str, repeat: Repeat) {
        self.metrics.repeated(request, repeat.name());
    }

    fn queue(metrics: &Metrics) -> (Self, WaitingSteps) {
        let (steps, waiting) = mpsc::channel(WAITING_STEPS);
        let metrics = metrics.clone();
        (Self { steps, metrics }, waiting)
    }

    pub fn publish(&self, event: FlowStepEvent) {
        self.metrics.stepped(
            event.flow_type,
            event.step,
            event.outcome.name(),
            event.reason,
        );
        if let Err(failure) = self.steps.try_send((event, trace_context::carried())) {
            let ((event, _), reason) = match failure {
                mpsc::error::TrySendError::Full(step) => (step, QUEUE_FULL),
                mpsc::error::TrySendError::Closed(step) => (step, SENDER_STOPPED),
            };
            self.metrics.dropped(reason);
            warn!(
                reason,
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

async fn send_in_order(
    producer: Producer,
    mut waiting: mpsc::Receiver<(FlowStepEvent, Trace)>,
    metrics: Metrics,
) {
    while let Some((event, trace)) = waiting.recv().await {
        let value = serde_json::to_vec(&event).expect("a flow step is JSON");
        if let Err(failure) = producer
            .send(event.flow_id.as_bytes(), value, event.occurred_at, &trace)
            .await
        {
            metrics.dropped(KAFKA);
            warn!(reason = KAFKA, step = event.step, flow_id = %event.flow_id, error = %failure, "Could not publish a flow step");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(flow_id: &str) -> FlowStepEvent {
        FlowStepEvent {
            flow_type: "REMITTANCE",
            flow_id: flow_id.into(),
            step: "REMITTANCE_REQUESTED",
            service: "remittance-service",
            outcome: FlowOutcome::Succeeded,
            reason: None,
            occurred_at: OffsetDateTime::UNIX_EPOCH,
            membership_id: None,
            amount: None,
        }
    }

    #[test]
    fn counts_each_step_that_finds_the_queue_full() {
        let metrics = Metrics::default();
        let (events, _waiting) = FlowEvents::queue(&metrics);

        for number in 0..WAITING_STEPS + 2 {
            events.publish(step(&format!("r-{number}")));
        }

        assert!(
            metrics
                .encode()
                .contains(r#"flow_steps_dropped_total{reason="queue_full"} 2"#),
            "{}",
            metrics.encode()
        );
    }

    #[test]
    fn counts_each_step_by_flow_step_outcome_and_reason_whether_kafka_takes_it_or_not() {
        let metrics = Metrics::default();
        let (events, waiting) = FlowEvents::queue(&metrics);
        drop(waiting);

        events.publish(step("r-1"));
        events.publish(step("r-2"));
        events.publish(FlowStepEvent {
            step: "BANK_TRANSFERRED",
            outcome: FlowOutcome::Failed,
            reason: Some("The bank refused the transfer"),
            ..step("r-3")
        });

        let text = metrics.encode();
        assert!(
            text.contains(
                r#"jaypay_flow_steps_total{flow_type="REMITTANCE",step="REMITTANCE_REQUESTED",outcome="SUCCEEDED",reason=""} 2"#
            ),
            "{text}"
        );
        assert!(
            text.contains(
                r#"jaypay_flow_steps_total{flow_type="REMITTANCE",step="BANK_TRANSFERRED",outcome="FAILED",reason="The bank refused the transfer"} 1"#
            ),
            "{text}"
        );
    }

    #[test]
    fn writes_the_fields_the_java_record_writes_with_nulls_and_an_iso_instant() {
        let event = FlowStepEvent {
            flow_type: "REMITTANCE",
            flow_id: "r-1".into(),
            step: "REMITTANCE_REQUESTED",
            service: "remittance-service",
            outcome: FlowOutcome::Succeeded,
            reason: None,
            occurred_at: OffsetDateTime::from_unix_timestamp_nanos(1_780_000_000_120_000_000)
                .unwrap(),
            membership_id: Some("7".into()),
            amount: Some(3000),
        };

        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"flowType":"REMITTANCE","flowId":"r-1","step":"REMITTANCE_REQUESTED","service":"remittance-service","outcome":"SUCCEEDED","reason":null,"occurredAt":"2026-05-28T20:26:40.120Z","membershipId":"7","amount":3000}"#
        );
    }

    #[test]
    fn counts_each_repeated_request_by_request_and_answer_on_the_metrics_it_was_given() {
        let metrics = Metrics::default();
        let (events, _waiting) = FlowEvents::waiting_on(&metrics);

        events.repeated("PAYMENT", Repeat::SameRequest);
        events.repeated("PAYMENT", Repeat::SameRequest);
        events.repeated("PAYMENT", Repeat::OtherContent);

        let text = metrics.encode();
        assert!(
            text.contains(
                r#"jaypay_repeated_requests_total{request="PAYMENT",answer="SAME_REQUEST"} 2"#
            ),
            "{text}"
        );
        assert!(
            text.contains(
                r#"jaypay_repeated_requests_total{request="PAYMENT",answer="OTHER_CONTENT"} 1"#
            ),
            "{text}"
        );
    }
}
