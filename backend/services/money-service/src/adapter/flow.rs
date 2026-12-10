use jaypay_common::flow::{FlowEvents, FlowOutcome, FlowStepEvent, Repeat};
use time::OffsetDateTime;

use crate::{
    NAME,
    adapter::{
        banking::{ChargeAnswer, RefundAnswer},
        recharge::RechargeOrder,
    },
    application::{RechargeSteps, Repeatable, RepeatedRequests},
    domain::{RechargeFailure, WalletChange},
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
        recharge: (&str, &str, i64),
        step: &'static str,
        outcome: FlowOutcome,
        reason: Option<&'static str>,
    ) {
        let (flow_id, membership_id, amount) = recharge;
        self.events.publish(FlowStepEvent {
            flow_type: "RECHARGE",
            flow_id: flow_id.to_owned(),
            step,
            service: NAME,
            outcome,
            reason,
            occurred_at: OffsetDateTime::now_utc(),
            membership_id: Some(membership_id.to_owned()),
            amount: Some(amount),
        });
    }

    pub fn membership_checked(&self, order: &RechargeOrder, valid: bool) {
        let (outcome, reason) = if valid {
            (FlowOutcome::Succeeded, None)
        } else {
            (
                FlowOutcome::Failed,
                Some("The member does not exist or is not valid"),
            )
        };
        self.publish(of_order(order), "MEMBERSHIP_CHECKED", outcome, reason);
    }

    pub fn account_checked(&self, order: &RechargeOrder, valid: bool) {
        let (outcome, reason) = if valid {
            (FlowOutcome::Succeeded, None)
        } else {
            (
                FlowOutcome::Failed,
                Some(RechargeFailure::BankAccountNotConfirmed.reason()),
            )
        };
        self.publish(of_order(order), "BANK_ACCOUNT_CHECKED", outcome, reason);
    }

    pub fn charged(&self, order: &RechargeOrder, answer: ChargeAnswer) {
        let (outcome, reason) = match answer {
            ChargeAnswer::Succeeded => (FlowOutcome::Succeeded, None),
            ChargeAnswer::Unconfirmed => (
                FlowOutcome::InProgress,
                Some("The bank has not confirmed the charge yet"),
            ),
            ChargeAnswer::Refused => (
                FlowOutcome::Failed,
                Some(RechargeFailure::ChargeRefused.reason()),
            ),
            ChargeAnswer::RefusedButMoved => (FlowOutcome::InProgress, Some(REFUSED_BUT_MOVED)),
        };
        self.publish(of_order(order), "BANK_CHARGED", outcome, reason);
    }

    pub fn rolled_back(&self, order: &RechargeOrder, answer: RefundAnswer) {
        let (outcome, reason) = match answer {
            RefundAnswer::Finished => (FlowOutcome::Succeeded, None),
            RefundAnswer::Unconfirmed => (
                FlowOutcome::InProgress,
                Some("The bank has not confirmed the refund yet"),
            ),
            RefundAnswer::Refused => (FlowOutcome::Failed, Some("The bank refused the refund")),
        };
        self.publish(of_order(order), "CHARGE_ROLLED_BACK", outcome, reason);
    }

    pub fn recharge_failed(&self, recharge: &WalletChange, failure: RechargeFailure) {
        self.publish(
            of_change(recharge),
            "RECHARGE_FAILED",
            FlowOutcome::Failed,
            Some(failure.reason()),
        );
    }

    pub fn wallet_increased(&self, recharge: &WalletChange) {
        self.publish(
            of_change(recharge),
            "WALLET_INCREASED",
            FlowOutcome::Succeeded,
            None,
        );
    }
}

fn of_order(order: &RechargeOrder) -> (&str, &str, i64) {
    (&order.recharge_id, &order.member, order.amount)
}

fn of_change(change: &WalletChange) -> (&str, &str, i64) {
    (&change.request_id, &change.membership_id, change.amount)
}

impl RechargeSteps for Flow {
    fn requested(&self, recharge: &WalletChange) {
        self.publish(
            of_change(recharge),
            "RECHARGE_REQUESTED",
            FlowOutcome::Succeeded,
            None,
        );
    }

    fn request_failed(&self, recharge: &WalletChange, failure: RechargeFailure) {
        self.publish(
            of_change(recharge),
            "RECHARGE_REQUESTED",
            FlowOutcome::Failed,
            Some(failure.reason()),
        );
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
