use jaypay_common::flow::{FlowEvents, FlowOutcome, FlowStepEvent, Repeat};
use time::OffsetDateTime;

use crate::{
    application::{FlowSteps, Repeatable, RepeatedRequests},
    domain::{NewPayment, Payment, PaymentStatus, PayoutStatus, Refund, RefundStatus, Refusal},
};

pub struct Flow {
    events: FlowEvents,
    service: &'static str,
}

impl Flow {
    pub fn new(events: FlowEvents, service: &'static str) -> Self {
        Self { events, service }
    }

    fn payment(
        &self,
        request: &NewPayment,
        step: &'static str,
        outcome: FlowOutcome,
        reason: Option<&'static str>,
    ) {
        self.events.publish(FlowStepEvent {
            flow_type: "PAYMENT",
            flow_id: request.request_id.as_str().to_owned(),
            step,
            service: self.service,
            outcome,
            reason,
            occurred_at: OffsetDateTime::now_utc(),
            membership_id: Some(request.payer.as_str().to_owned()),
            amount: Some(request.price.amount()),
        });
    }

    fn settlement(
        &self,
        payment: &Payment,
        step: &'static str,
        outcome: FlowOutcome,
        reason: Option<&'static str>,
    ) {
        self.events.publish(FlowStepEvent {
            flow_type: "SETTLEMENT",
            flow_id: payment.settlement_id(),
            step,
            service: self.service,
            outcome,
            reason,
            occurred_at: OffsetDateTime::now_utc(),
            membership_id: Some(payment.request.merchant.as_str().to_owned()),
            amount: Some(payment.payout_due()),
        });
    }

    fn refund(
        &self,
        refund: &Refund,
        step: &'static str,
        outcome: FlowOutcome,
        reason: Option<&'static str>,
    ) {
        self.events.publish(FlowStepEvent {
            flow_type: "REFUND",
            flow_id: refund.flow_id(),
            step,
            service: self.service,
            outcome,
            reason,
            occurred_at: OffsetDateTime::now_utc(),
            membership_id: Some(refund.payer.as_str().to_owned()),
            amount: Some(refund.split.amount),
        });
    }
}

impl FlowSteps for Flow {
    fn requested(&self, payment: &Payment) {
        self.payment(
            &payment.request,
            "PAYMENT_REQUESTED",
            FlowOutcome::Succeeded,
            None,
        );
    }

    fn refused(&self, request: &NewPayment, refusal: Refusal) {
        let reason = match refusal {
            Refusal::InvalidPayer => "The payer does not exist or is not valid",
            Refusal::InvalidMerchant => {
                "The merchant does not exist, is not valid or is not a corporate member"
            }
            Refusal::MerchantSuspended => "The merchant is switched off",
        };
        self.payment(
            request,
            "PAYMENT_REQUESTED",
            FlowOutcome::Failed,
            Some(reason),
        );
    }

    fn concluded(&self, payment: &Payment) {
        match payment.status {
            PaymentStatus::Paid => self.payment(
                &payment.request,
                "PAYER_DEBITED",
                FlowOutcome::Succeeded,
                None,
            ),
            PaymentStatus::Failed => self.payment(
                &payment.request,
                "PAYER_DEBITED",
                FlowOutcome::Failed,
                Some("money-service refused to take the price from the payer's wallet"),
            ),
            PaymentStatus::Requested | PaymentStatus::Settled => {}
        }
    }

    fn waiting_for_account(&self, payment: &Payment) {
        self.settlement(
            payment,
            "SETTLEMENT_STARTED",
            FlowOutcome::InProgress,
            Some(
                "The merchant has no registered bank account, so the payment waits for a later run",
            ),
        );
    }

    fn waiting_for_a_valid_account(&self, payment: &Payment) {
        self.settlement(
            payment,
            "SETTLEMENT_STARTED",
            FlowOutcome::InProgress,
            Some(
                "The bank account of the merchant is not valid, so nothing is sent and the payment waits for a later run",
            ),
        );
    }

    fn settlement_started(&self, payment: &Payment) {
        self.settlement(payment, "SETTLEMENT_STARTED", FlowOutcome::Succeeded, None);
    }

    fn paid_out(&self, payment: &Payment, payout: PayoutStatus) {
        match payout {
            status if status.moved_money() => {
                self.settlement(payment, "MERCHANT_PAID_OUT", FlowOutcome::Succeeded, None)
            }
            PayoutStatus::Refused => self.settlement(
                payment,
                "MERCHANT_PAID_OUT",
                FlowOutcome::Failed,
                Some("The bank refused the payout to the merchant"),
            ),
            _ => {}
        }
    }

    fn settled(&self, payment: &Payment) {
        self.settlement(payment, "PAYMENT_SETTLED", FlowOutcome::Succeeded, None);
    }

    fn refund_asked(&self, refund: &Refund) {
        self.refund(refund, "REFUND_REQUESTED", FlowOutcome::Succeeded, None);
    }

    fn refund_concluded(&self, refund: &Refund) {
        match refund.status {
            RefundStatus::Succeeded => {
                self.refund(refund, "PAYER_REFUNDED", FlowOutcome::Succeeded, None)
            }
            RefundStatus::Refused => self.refund(
                refund,
                "PAYER_REFUNDED",
                FlowOutcome::Failed,
                refund.refusal.map(|refusal| refusal.as_str()),
            ),
            RefundStatus::NoWalletToReceive => self.refund(
                refund,
                "PAYER_REFUNDED",
                FlowOutcome::InProgress,
                Some("The payer has no wallet to receive the refund, so it waits for staff"),
            ),
            RefundStatus::Requested | RefundStatus::AwaitingApproval => {}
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
