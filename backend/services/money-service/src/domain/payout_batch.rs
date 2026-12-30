mod draft;
mod evidence;
mod handover;
mod recheck;
mod release;
mod resend;
mod work;

use uuid::Uuid;

pub use draft::{DraftVerdict, DroppedBecause, WholeDraft};
pub use evidence::{
    BatchEvidence, BatchKnown, BatchOutcome, EvidenceVerdict, HeldBecause, NOT_SENT, Returned,
    SentBack,
};
pub use handover::{HandedOverBefore, Handover, HandoverSeen, NotHandedOver, PayoutToHandOver};
pub use recheck::{Checked, RecheckOutcome};
pub use release::{HeldBatch, OnTheStatements, Seen, StatementDays, Statements, Unmet};
pub use resend::{ReturnWaits, ReturnedBatch, first_wait};
pub use work::{BatchWork, Kept, PaymentSeen, PaymentStep, Progress, Sending, StoppedBecause};

pub const MOST_PAYMENTS_OF_A_RECORDING: usize = 100;
pub const MOST_PAYMENTS_OF_A_BATCH: i64 = 10_000;

pub fn attempt_key(batch_id: Uuid) -> String {
    format!("payout-batch-{batch_id}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchWaits {
    DraftStopped,
    HeldByEvidence,
    LastBatchUnfinished,
    OfAnotherIncarnation,
    TooManyPayments,
    ReturnNotOnTheStatement,
    NewAccountNeeded,
    OwesMore,
    LimitNotApproved,
    OverTheMaximum,
}

impl BatchWaits {
    pub fn name(self) -> &'static str {
        match self {
            Self::DraftStopped => "DRAFT_STOPPED",
            Self::HeldByEvidence => "HELD_BY_EVIDENCE",
            Self::LastBatchUnfinished => "LAST_BATCH_UNFINISHED",
            Self::OfAnotherIncarnation => "OF_ANOTHER_INCARNATION",
            Self::TooManyPayments => "TOO_MANY_PAYMENTS",
            Self::ReturnNotOnTheStatement => "RETURN_NOT_ON_THE_STATEMENT",
            Self::NewAccountNeeded => "NEW_ACCOUNT_NEEDED",
            Self::OwesMore => "OWES_MORE",
            Self::LimitNotApproved => "LIMIT_NOT_APPROVED",
            Self::OverTheMaximum => "OVER_THE_MAXIMUM",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatchStanding {
    pub payments: i64,
    pub recorded: i64,
    pub coming: i64,
    pub receivable: i64,
    pub maximum: i64,
    pub held: bool,
    pub last_unfinished: bool,
    pub refused_for_this_account: bool,
    pub returned: Option<ReturnWaits>,
    pub of_another_incarnation: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchVerdict {
    Ready { amount: i64 },
    NothingToSend,
    Waits { reason: BatchWaits, amount: i64 },
}

impl BatchStanding {
    pub fn verdict(self) -> BatchVerdict {
        if self.recorded == 0 && self.coming == 0 && !self.last_unfinished {
            return BatchVerdict::NothingToSend;
        }
        let offset = self.coming.min(self.receivable.max(0));
        let still_owed = self.receivable - offset;
        let amount = self.recorded.saturating_add(self.coming - offset);
        let waits = |reason| BatchVerdict::Waits { reason, amount };
        if self.held {
            waits(BatchWaits::HeldByEvidence)
        } else if self.last_unfinished {
            waits(BatchWaits::LastBatchUnfinished)
        } else if self.of_another_incarnation {
            waits(BatchWaits::OfAnotherIncarnation)
        } else if self.payments > MOST_PAYMENTS_OF_A_BATCH {
            waits(BatchWaits::TooManyPayments)
        } else if amount < still_owed {
            waits(BatchWaits::OwesMore)
        } else if amount == 0 {
            BatchVerdict::Ready { amount }
        } else if self.returned == Some(ReturnWaits::ForTheStatement) {
            waits(BatchWaits::ReturnNotOnTheStatement)
        } else if self.refused_for_this_account || self.returned.is_some() {
            waits(BatchWaits::NewAccountNeeded)
        } else if self.maximum == 0 {
            waits(BatchWaits::LimitNotApproved)
        } else if amount > self.maximum {
            waits(BatchWaits::OverTheMaximum)
        } else {
            BatchVerdict::Ready { amount }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Exposure {
    pub round: i64,
    pub unresolved: i64,
}

impl Exposure {
    pub fn charged(self, amount: i64, limit: Self) -> Option<Self> {
        let round = self.round.checked_add(amount)?;
        let unresolved = self.unresolved.checked_add(amount)?;
        (amount > 0 && round <= limit.round && unresolved <= limit.unresolved)
            .then_some(Self { round, unresolved })
    }
}

#[cfg(test)]
mod tests;
