use std::sync::Arc;

use jaypay_common::{
    approval_book::{ApprovalRequest, CarriedOut, CarryOut},
    staff::StaffReason,
};
use uuid::Uuid;

use crate::{
    application::{RemittanceUseCases, ReviewRefused},
    domain::{Reason, ReasonCode, ReviewActionKind},
};

pub const SERVICE: &str = "remittance-service";
const SUBJECT_PREFIX: &str = "remittance:review:";

pub fn subject(id: Uuid) -> String {
    format!("{SUBJECT_PREFIX}{id}")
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

fn asked(request: &ApprovalRequest) -> Option<(Uuid, ReviewActionKind)> {
    let id = request.subject.strip_prefix(SUBJECT_PREFIX)?.parse().ok()?;
    Some((id, ReviewActionKind::named(&request.action)?))
}

pub struct RemittanceCarry<S> {
    pub remittances: Arc<S>,
    #[cfg(feature = "failpoints")]
    pub failpoints: Arc<crate::failpoints::FailPointRegistry>,
}

impl<S: RemittanceUseCases> CarryOut for RemittanceCarry<S> {
    async fn carry_out(&self, request: &ApprovalRequest) -> CarriedOut {
        #[cfg(feature = "failpoints")]
        fail_parallel::fail_point!(
            self.failpoints.clone(),
            crate::failpoints::APPROVAL_BEFORE_CARRY_OUT
        );
        let (Some((id, kind)), Some(reason)) = (asked(request), reason_of(&request.carried_by()))
        else {
            return CarriedOut::Overtaken("ACTION_UNREADABLE".to_owned());
        };
        match self
            .remittances
            .act_on_review(id, kind, reason, Some(request.id))
            .await
        {
            Ok(acted) => CarriedOut::Done(acted.outcome.as_str().to_owned()),
            Err(ReviewRefused::NotInReview) => CarriedOut::Overtaken("NOT_IN_REVIEW".to_owned()),
            Err(ReviewRefused::ActionDoesNotFit) => {
                CarriedOut::Overtaken("ACTION_DOES_NOT_FIT".to_owned())
            }
            Err(ReviewRefused::Arrived(_)) => CarriedOut::Overtaken("BANK_SAID_PAID".to_owned()),
            Err(ReviewRefused::TransferNeverSent) => {
                CarriedOut::Overtaken("TRANSFER_NEVER_SENT".to_owned())
            }
            Err(ReviewRefused::DebitNotConfirmed) => {
                CarriedOut::Overtaken("DEBIT_NOT_CONFIRMED".to_owned())
            }
            Err(refused) => CarriedOut::NotYet(format!("{refused:?}")),
        }
    }

    async fn still_fits(&self, request: &ApprovalRequest) -> Option<bool> {
        let (id, kind) = asked(request)?;
        self.remittances
            .in_review(id)
            .await
            .ok()
            .map(|review| review.is_some_and(|review| kind.fits(review.reason)))
    }
}
