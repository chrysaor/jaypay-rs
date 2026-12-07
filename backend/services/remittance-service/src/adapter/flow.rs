use jaypay_common::flow::{FlowEvents, FlowOutcome, FlowStepEvent, Repeat};
use time::OffsetDateTime;

use crate::{
    application::{FlowSteps, Repeatable, RepeatedRequests},
    domain::{NewRemittance, Refusal, Remittance, Status},
};

pub struct Flow {
    events: FlowEvents,
    service: &'static str,
}

impl Flow {
    pub fn new(events: FlowEvents, service: &'static str) -> Self {
        Self { events, service }
    }

    fn publish(
        &self,
        request: &NewRemittance,
        step: &'static str,
        outcome: FlowOutcome,
        reason: Option<&'static str>,
    ) {
        self.events.publish(FlowStepEvent {
            flow_type: "REMITTANCE",
            flow_id: request.request_id.as_str().to_owned(),
            step,
            service: self.service,
            outcome,
            reason,
            occurred_at: OffsetDateTime::now_utc(),
            membership_id: Some(request.from.as_str().to_owned()),
            amount: Some(request.amount),
        });
    }
}

fn report(from: Status, to: Status) -> Option<(&'static str, FlowOutcome, Option<&'static str>)> {
    use FlowOutcome::{Failed, Succeeded};
    use Status::{Completed, Debited, Refunded, Refunding, Requested, Transferring};
    Some(match (from, to) {
        (Requested, Debited) => ("SENDER_DEBITED", Succeeded, None),
        (Requested, Status::Failed) => (
            "SENDER_DEBITED",
            Failed,
            Some("money-service refused to take the amount from the sender's wallet"),
        ),
        (Debited, Completed) => ("RECEIVER_CREDITED", Succeeded, None),
        (Debited, Refunding) => (
            "RECEIVER_CREDITED",
            Failed,
            Some("money-service refused to add the amount to the receiver's wallet"),
        ),
        (Transferring, Completed) => ("BANK_TRANSFERRED", Succeeded, None),
        (Transferring, Refunding) => (
            "BANK_TRANSFERRED",
            Failed,
            Some("The bank refused the transfer"),
        ),
        (Refunding, Refunded) => ("SENDER_REFUNDED", Succeeded, None),
        (Refunding, Status::RefundClosed) => (
            "SENDER_REFUNDED",
            Failed,
            Some("money-service refused the refund of the sender and a person closed it"),
        ),
        _ => return None,
    })
}

impl FlowSteps for Flow {
    fn requested(&self, remittance: &Remittance) {
        self.publish(
            &remittance.request,
            "REMITTANCE_REQUESTED",
            FlowOutcome::Succeeded,
            None,
        );
    }

    fn refused(&self, request: &NewRemittance, refusal: Refusal) {
        let reason = match refusal {
            Refusal::InvalidSender => "The sender does not exist or is not valid",
            Refusal::InvalidReceiver => "The receiver does not exist or is not valid",
            Refusal::InvalidBankAccount => "The bank did not confirm the receiving account",
        };
        self.publish(
            request,
            "REMITTANCE_REQUESTED",
            FlowOutcome::Failed,
            Some(reason),
        );
    }

    fn advanced(&self, remittance: &Remittance, to: Status) {
        if let Some((step, outcome, reason)) = report(remittance.status, to) {
            self.publish(&remittance.request, step, outcome, reason);
        }
    }
}

impl RepeatedRequests for Flow {
    fn same_request(&self, request: Repeatable) {
        self.events.repeated(request.name(), Repeat::SameRequest);
    }

    fn other_content(&self, request: Repeatable) {
        self.events.repeated(request.name(), Repeat::OtherContent);
    }
}
