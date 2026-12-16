use crate::safety::RefundSafety;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Resolution {
    Charged,
    Refunded,
}

impl Resolution {
    pub const ALL: [Self; 2] = [Self::Charged, Self::Refunded];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChargeEvidence {
    Moved { amount: i64 },
    NotMoved,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    Here,
    Elsewhere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Review {
    Open,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pending {
    Nothing,
    ThisAction,
    AnotherAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Approval {
    NotNeeded,
    Given,
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OnTheLedger {
    Held { amount: i64 },
    Credited { amount: i64 },
    Released { amount: i64 },
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Facts {
    pub amount: i64,
    pub owner: Owner,
    pub review: Review,
    pub pending: Pending,
    pub approval: Approval,
    pub refund: RefundSafety,
    pub charge: ChargeEvidence,
    pub ledger: OnTheLedger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Refusal {
    NotOwnedHere,
    NotInReview,
    AnotherActionPending,
    ApprovalMissing,
    EvidenceConflicts,
    RefundedByTheBank,
    RefundNotSettled,
    ChargeNotConfirmed,
    ChargeOfAnotherAmount,
    NotHeldOnTheLedger,
}

impl Refusal {
    pub fn name(self) -> &'static str {
        match self {
            Self::NotOwnedHere => "TOP_UP_OWNED_ELSEWHERE",
            Self::NotInReview => "NOT_IN_REVIEW",
            Self::AnotherActionPending => "REVIEW_ACTION_NOT_FINISHED",
            Self::ApprovalMissing => "APPROVAL_MISSING",
            Self::EvidenceConflicts => "REFUND_EVIDENCE_CONFLICTS",
            Self::RefundedByTheBank => "REFUNDED_BY_THE_BANK",
            Self::RefundNotSettled => "REFUND_NOT_SETTLED",
            Self::ChargeNotConfirmed => "CHARGE_NOT_CONFIRMED",
            Self::ChargeOfAnotherAmount => "CHARGE_OF_ANOTHER_AMOUNT",
            Self::NotHeldOnTheLedger => "NOT_HELD_ON_THE_LEDGER",
        }
    }

    pub fn may_pass_without_a_person(self) -> bool {
        matches!(
            self,
            Self::AnotherActionPending | Self::RefundNotSettled | Self::ChargeNotConfirmed
        )
    }
}

pub fn decide(resolution: Resolution, facts: &Facts) -> Result<(), Refusal> {
    if facts.owner != Owner::Here {
        return Err(Refusal::NotOwnedHere);
    }
    let repeats = facts.pending == Pending::ThisAction;
    if facts.review != Review::Open {
        return Err(Refusal::NotInReview);
    }
    if facts.pending == Pending::AnotherAction {
        return Err(Refusal::AnotherActionPending);
    }
    if facts.approval == Approval::Missing {
        return Err(Refusal::ApprovalMissing);
    }
    match (facts.refund, resolution) {
        (RefundSafety::Conflict, _) => return Err(Refusal::EvidenceConflicts),
        (RefundSafety::Unknown, _) => return Err(Refusal::RefundNotSettled),
        (RefundSafety::RollbackCompleted, Resolution::Charged) => {
            return Err(Refusal::RefundedByTheBank);
        }
        (RefundSafety::RollbackCompleted, Resolution::Refunded)
        | (RefundSafety::NeverRequested | RefundSafety::TerminalNoRefund, _) => {}
    }
    if resolution == Resolution::Charged {
        match facts.charge {
            ChargeEvidence::Moved { amount } if amount == facts.amount => {}
            ChargeEvidence::Moved { .. } => return Err(Refusal::ChargeOfAnotherAmount),
            ChargeEvidence::NotMoved | ChargeEvidence::Unknown => {
                return Err(Refusal::ChargeNotConfirmed);
            }
        }
    }
    let eligible = match (resolution, facts.ledger) {
        (_, OnTheLedger::Held { amount }) => amount == facts.amount,
        (Resolution::Charged, OnTheLedger::Credited { amount })
        | (Resolution::Refunded, OnTheLedger::Released { amount }) => {
            repeats && amount == facts.amount
        }
        _ => false,
    };
    if eligible {
        Ok(())
    } else {
        Err(Refusal::NotHeldOnTheLedger)
    }
}
