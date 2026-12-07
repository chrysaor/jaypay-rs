use std::sync::Arc;

use jaypay_common::{
    approval_book::{ApprovalRequest, CarriedOut, CarryOut},
    staff::StaffReason,
};

use crate::{
    application::{ActionRefused, PaymentUseCases},
    domain::{PayoutStatus, Reason, ReasonCode},
};

pub const SERVICE: &str = "payment-service";
pub const CLOSE_AS_PAID: &str = "CLOSE_AS_PAID";
pub const CLOSE_AS_NOT_PAID: &str = "CLOSE_AS_NOT_PAID";
const SUBJECT_PREFIX: &str = "payment:payout:";

pub fn subject(payout_id: i64) -> String {
    format!("{SUBJECT_PREFIX}{payout_id}")
}

pub fn action_of(closed_as: PayoutStatus) -> &'static str {
    if closed_as == PayoutStatus::ClosedAsPaid {
        CLOSE_AS_PAID
    } else {
        CLOSE_AS_NOT_PAID
    }
}

pub fn staff_reason(reason: &Reason) -> StaffReason {
    StaffReason {
        code: reason.code.as_str(),
        note: reason.note.clone(),
        reference: reason.reference.clone(),
        staff: reason.staff.clone(),
    }
}

fn reason_of(by: &StaffReason) -> Option<Reason> {
    Some(Reason {
        code: ReasonCode::parse(by.code)?,
        note: by.note.clone(),
        reference: by.reference.clone(),
        staff: by.staff.clone(),
    })
}

fn asked(request: &ApprovalRequest) -> Option<(i64, PayoutStatus)> {
    let payout_id = request.subject.strip_prefix(SUBJECT_PREFIX)?.parse().ok()?;
    let closed_as = match request.action.as_str() {
        CLOSE_AS_PAID => PayoutStatus::ClosedAsPaid,
        CLOSE_AS_NOT_PAID => PayoutStatus::ClosedAsNotPaid,
        _ => return None,
    };
    Some((payout_id, closed_as))
}

pub struct PaymentCarry<S> {
    pub payments: Arc<S>,
    #[cfg(feature = "failpoints")]
    pub failpoints: Arc<crate::failpoints::FailPointRegistry>,
}

impl<S: PaymentUseCases> CarryOut for PaymentCarry<S> {
    async fn carry_out(&self, request: &ApprovalRequest) -> CarriedOut {
        #[cfg(feature = "failpoints")]
        fail_parallel::fail_point!(
            self.failpoints.clone(),
            crate::failpoints::APPROVAL_BEFORE_CARRY_OUT
        );
        let (Some((payout_id, closed_as)), Some(reason)) =
            (asked(request), reason_of(&request.carried_by()))
        else {
            return CarriedOut::Overtaken("ACTION_UNREADABLE".to_owned());
        };
        match self
            .payments
            .close_payout(payout_id, closed_as, reason, Some(request.id))
            .await
        {
            Ok(payout) if payout.status == closed_as => {
                CarriedOut::Done(closed_as.as_str().to_owned())
            }
            Ok(_) | Err(ActionRefused::BankAnswered) => {
                CarriedOut::Overtaken("BANK_ANSWERED".to_owned())
            }
            Err(ActionRefused::NotWaiting) => CarriedOut::Overtaken("NOT_IN_REVIEW".to_owned()),
            Err(refused) => CarriedOut::NotYet(format!("{refused:?}")),
        }
    }

    async fn still_fits(&self, request: &ApprovalRequest) -> Option<bool> {
        let (payout_id, _) = asked(request)?;
        self.payments
            .payout_in_review(payout_id)
            .await
            .ok()
            .map(|payout| payout.is_some())
    }
}
