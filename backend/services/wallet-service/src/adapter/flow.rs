use jaypay_common::flow::{FlowEvents, FlowOutcome, FlowStepEvent};
use time::OffsetDateTime;

use crate::NAME;

use super::{
    banking::{ChargeAnswer, RefundAnswer},
    ledger::{LedgerAnswer, LedgerStep},
    top_up::{Answered, Failure, Posted, TopUpMessage, TopUpOrder},
};

const REFUSED_BUT_MOVED: &str =
    "The bank refused the charge although the money moved, so a person settles it";

#[derive(Clone)]
pub struct Flow {
    events: FlowEvents,
}

impl Flow {
    pub fn new(events: FlowEvents) -> Self {
        Self { events }
    }

    fn publish(
        &self,
        order: &TopUpOrder,
        step: &'static str,
        outcome: FlowOutcome,
        reason: Option<&'static str>,
    ) {
        self.events.publish(FlowStepEvent {
            flow_type: "RECHARGE",
            flow_id: order.request_id.clone(),
            step,
            service: NAME,
            outcome,
            reason,
            occurred_at: OffsetDateTime::now_utc(),
            membership_id: Some(order.member.clone()),
            amount: Some(order.amount),
        });
    }

    pub fn requested(&self, order: &TopUpOrder) {
        self.publish(order, "RECHARGE_REQUESTED", FlowOutcome::Succeeded, None);
    }

    pub fn request_failed(&self, order: &TopUpOrder, failure: Failure) {
        self.publish(
            order,
            "RECHARGE_REQUESTED",
            FlowOutcome::Failed,
            Some(failure.reason()),
        );
    }

    pub fn told(&self, answered: &Answered) {
        use TopUpMessage as M;
        let order = &answered.order;
        let (step, outcome, reason) = match &answered.reply {
            M::MembershipChecked { valid: true, .. } => {
                ("MEMBERSHIP_CHECKED", FlowOutcome::Succeeded, None)
            }
            M::MembershipChecked { valid: false, .. } => (
                "MEMBERSHIP_CHECKED",
                FlowOutcome::Failed,
                Some("The member does not exist or is not valid"),
            ),
            M::AccountChecked { valid: true, .. } => {
                ("BANK_ACCOUNT_CHECKED", FlowOutcome::Succeeded, None)
            }
            M::AccountChecked { valid: false, .. } => (
                "BANK_ACCOUNT_CHECKED",
                FlowOutcome::Failed,
                Some(Failure::BankAccountNotConfirmed.reason()),
            ),
            M::Claimed {
                answer: LedgerAnswer::Refused(_),
                ..
            } => (
                "RECHARGE_FAILED",
                FlowOutcome::Failed,
                Some(Failure::RequestIdReused.reason()),
            ),
            M::Charged { answer, .. } => {
                let (outcome, reason) = charged(*answer);
                ("BANK_CHARGED", outcome, reason)
            }
            M::RolledBack { answer, .. } => {
                let (outcome, reason) = rolled_back(*answer);
                ("CHARGE_ROLLED_BACK", outcome, reason)
            }
            M::LedgerAnswered {
                step: LedgerStep::Credit,
                answer: LedgerAnswer::Carried,
                ..
            }
            | M::EntryPosted {
                posted: Posted::Credit,
                ..
            } => ("WALLET_INCREASED", FlowOutcome::Succeeded, None),
            M::LedgerAnswered {
                step: LedgerStep::Void,
                answer: LedgerAnswer::Carried,
                ..
            } => match answered.failure {
                Some(Failure::NoBankAccount) | None => return,
                Some(failure) => (
                    "RECHARGE_FAILED",
                    FlowOutcome::Failed,
                    Some(failure.reason()),
                ),
            },
            _ => return,
        };
        self.publish(order, step, outcome, reason);
    }
}

fn charged(answer: ChargeAnswer) -> (FlowOutcome, Option<&'static str>) {
    match answer {
        ChargeAnswer::Succeeded => (FlowOutcome::Succeeded, None),
        ChargeAnswer::Unconfirmed => (
            FlowOutcome::InProgress,
            Some("The bank has not confirmed the charge yet"),
        ),
        ChargeAnswer::Refused => (FlowOutcome::Failed, Some(Failure::ChargeRefused.reason())),
        ChargeAnswer::RefusedButMoved => (FlowOutcome::InProgress, Some(REFUSED_BUT_MOVED)),
    }
}

fn rolled_back(answer: RefundAnswer) -> (FlowOutcome, Option<&'static str>) {
    match answer {
        RefundAnswer::Finished => (FlowOutcome::Succeeded, None),
        RefundAnswer::Unconfirmed => (
            FlowOutcome::InProgress,
            Some("The bank has not confirmed the refund yet"),
        ),
        RefundAnswer::Refused => (FlowOutcome::Failed, Some("The bank refused the refund")),
    }
}
