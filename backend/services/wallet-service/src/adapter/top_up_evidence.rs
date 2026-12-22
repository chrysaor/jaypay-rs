use jaypay_top_up_review::Resolution;

use super::{
    ledger::LedgerStep,
    top_up::{Review, Stage},
};
use crate::domain::top_up_check::Standing;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReviewTrail {
    pub settling: Option<Resolution>,
    pub settled: Option<Resolution>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Contradiction;

pub fn standing(stage: &Stage, review: ReviewTrail) -> Result<Standing, Contradiction> {
    use Stage as S;
    match (stage, review.settling, review.settled) {
        (S::ReviewNeeded { .. }, None, None) => Ok(Standing::InReview),
        (S::ReviewNeeded { .. }, Some(resolution), None) => Ok(Standing::Settling(resolution)),
        (S::Recharged, None, Some(Resolution::Charged)) => Ok(Standing::CreditedAfterReview),
        (S::RolledBack, None, Some(Resolution::Refunded)) => Ok(Standing::RefundedAfterReview),
        (_, Some(_), _) | (_, _, Some(_)) => Err(Contradiction),
        (stage, None, None) => Ok(match stage {
            S::CheckingMembership
            | S::CheckingAccount
            | S::Charging
            | S::AskingAboutCharge
            | S::Voiding(_)
            | S::VoidingBeforeRollback
            | S::RollingBack { .. } => Standing::NothingAsked,
            S::Crediting => Standing::Crediting,
            S::Asking { .. }
            | S::HoldingForReview {
                reason: Review::RefundUnconfirmed,
                ..
            } => Standing::Held,
            S::HoldingToAsk | S::HoldingForReview { .. } => Standing::Holding,
            S::Releasing => Standing::Releasing,
            S::ReviewNeeded { .. } => Standing::InReview,
            S::Recharged => Standing::Credited,
            S::Failed(_) => Standing::Failed,
            S::RolledBack => Standing::RolledBack,
            S::LedgerRefused { step, .. } => Standing::Refused {
                held: matches!(step, LedgerStep::Release(_)),
            },
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{ledger::Held, top_up::Failure};

    const NOT_REVIEWED: ReviewTrail = ReviewTrail {
        settling: None,
        settled: None,
    };

    fn in_review() -> Stage {
        Stage::ReviewNeeded {
            attempts: 1,
            reason: Review::RefundRefused,
        }
    }

    fn holding_for(reason: Review) -> Stage {
        Stage::HoldingForReview {
            attempts: 6,
            reason,
        }
    }

    fn refused(step: LedgerStep) -> Stage {
        Stage::LedgerRefused {
            step,
            error: "ENTRY_NOT_POSTABLE".to_owned(),
        }
    }

    #[test]
    fn each_stage_says_which_postings_the_ledger_may_hold() {
        for (stage, expected) in [
            (Stage::CheckingMembership, Standing::NothingAsked),
            (Stage::CheckingAccount, Standing::NothingAsked),
            (Stage::Charging, Standing::NothingAsked),
            (Stage::AskingAboutCharge, Standing::NothingAsked),
            (
                Stage::Voiding(Failure::ChargeRefused),
                Standing::NothingAsked,
            ),
            (Stage::VoidingBeforeRollback, Standing::NothingAsked),
            (Stage::RollingBack { sent: 1 }, Standing::NothingAsked),
            (Stage::Crediting, Standing::Crediting),
            (Stage::HoldingToAsk, Standing::Holding),
            (
                holding_for(Review::ChargeRefusedButMoved),
                Standing::Holding,
            ),
            (holding_for(Review::RefundRefused), Standing::Holding),
            (holding_for(Review::RefundUnconfirmed), Standing::Held),
            (Stage::Asking { asked: 2 }, Standing::Held),
            (Stage::Releasing, Standing::Releasing),
            (in_review(), Standing::InReview),
            (Stage::Recharged, Standing::Credited),
            (Stage::Failed(Failure::DeadlinePassed), Standing::Failed),
            (Stage::RolledBack, Standing::RolledBack),
            (
                refused(LedgerStep::Credit),
                Standing::Refused { held: false },
            ),
            (refused(LedgerStep::Void), Standing::Refused { held: false }),
            (
                refused(LedgerStep::Hold(Held::RefusedCharge)),
                Standing::Refused { held: false },
            ),
            (
                refused(LedgerStep::Release(Held::RefundUnconfirmed)),
                Standing::Refused { held: true },
            ),
        ] {
            assert_eq!(standing(&stage, NOT_REVIEWED), Ok(expected), "{stage:?}");
        }
    }

    #[test]
    fn a_review_settles_only_the_way_a_person_chose() {
        use Resolution::{Charged, Refunded};
        for (stage, settling, settled, expected) in [
            (
                in_review(),
                Some(Charged),
                None,
                Ok(Standing::Settling(Charged)),
            ),
            (
                in_review(),
                Some(Refunded),
                None,
                Ok(Standing::Settling(Refunded)),
            ),
            (
                Stage::Recharged,
                None,
                Some(Charged),
                Ok(Standing::CreditedAfterReview),
            ),
            (
                Stage::RolledBack,
                None,
                Some(Refunded),
                Ok(Standing::RefundedAfterReview),
            ),
            (Stage::Recharged, None, Some(Refunded), Err(Contradiction)),
            (Stage::RolledBack, None, Some(Charged), Err(Contradiction)),
            (in_review(), None, Some(Charged), Err(Contradiction)),
            (
                Stage::Recharged,
                Some(Charged),
                Some(Charged),
                Err(Contradiction),
            ),
            (Stage::Crediting, Some(Charged), None, Err(Contradiction)),
        ] {
            assert_eq!(
                standing(&stage, ReviewTrail { settling, settled }),
                expected,
                "{stage:?} {settling:?} {settled:?}"
            );
        }
    }
}
