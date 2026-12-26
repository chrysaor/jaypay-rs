use jaypay_top_up_review::Resolution;

use super::{
    ledger::{Held, LedgerStep},
    reviews::held_for,
    top_up::{Review, Stage},
};
use crate::domain::top_up_check::{Asked, Hold, Standing};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReviewTrail {
    pub settling: Option<Resolution>,
    pub settled: Option<Resolution>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Contradiction;

fn hold(held: Held) -> Hold {
    match held {
        Held::RefusedCharge => Hold::RefusedCharge,
        Held::RefundUnconfirmed => Hold::RefundUnconfirmed,
    }
}

fn asked(step: LedgerStep) -> Asked {
    match step {
        LedgerStep::Credit => Asked::Credit,
        LedgerStep::Void => Asked::Void,
        LedgerStep::Hold(held) => Asked::Hold(hold(held)),
        LedgerStep::Release(held) => Asked::Release(hold(held)),
    }
}

pub fn standing(stage: &Stage, review: ReviewTrail) -> Result<Standing, Contradiction> {
    use Stage as S;
    match (stage, review.settling, review.settled) {
        (S::ReviewNeeded { reason, .. }, None, None) => {
            Ok(Standing::InReview(hold(held_for(*reason))))
        }
        (S::ReviewNeeded { reason, .. }, Some(resolution), None) => {
            Ok(Standing::Settling(hold(held_for(*reason)), resolution))
        }
        (S::Recharged, None, Some(Resolution::Charged)) => Ok(Standing::CreditedAfterReview),
        (S::RolledBack, None, Some(Resolution::Refunded)) => Ok(Standing::RefundedAfterReview),
        (_, Some(_), _) | (_, _, Some(_)) => Err(Contradiction),
        (stage, None, None) => Ok(match stage {
            S::CheckingMembership | S::CheckingAccount | S::Charging | S::AskingAboutCharge => {
                Standing::NothingAsked
            }
            S::Voiding(_) | S::VoidingBeforeRollback => Standing::Voiding,
            S::RollingBack { .. } => Standing::RollingBack,
            S::Crediting => Standing::Crediting,
            S::HoldingForReview {
                reason: Review::ChargeRefusedButMoved,
                ..
            } => Standing::HoldingARefusedCharge,
            S::HoldingToAsk
            | S::HoldingForReview {
                reason: Review::RefundRefused,
                ..
            } => Standing::HoldingARefund,
            S::Asking { .. }
            | S::HoldingForReview {
                reason: Review::RefundUnconfirmed,
                ..
            } => Standing::HeldForARefund,
            S::Releasing => Standing::Releasing,
            S::ReviewNeeded { reason, .. } => Standing::InReview(hold(held_for(*reason))),
            S::Recharged => Standing::Credited,
            S::Failed(super::top_up::Failure::RequestIdReused) => Standing::ClaimRefused,
            S::Failed(_) => Standing::Failed,
            S::RolledBack => Standing::RolledBack,
            S::LedgerRefused { step, .. } => Standing::Refused(asked(*step)),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::top_up::Failure;

    const NOT_REVIEWED: ReviewTrail = ReviewTrail {
        settling: None,
        settled: None,
    };

    fn in_review() -> Stage {
        in_review_for(Review::RefundRefused)
    }

    fn in_review_for(reason: Review) -> Stage {
        Stage::ReviewNeeded {
            attempts: 1,
            reason,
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
            (Stage::Voiding(Failure::ChargeRefused), Standing::Voiding),
            (Stage::VoidingBeforeRollback, Standing::Voiding),
            (Stage::RollingBack { sent: 1 }, Standing::RollingBack),
            (Stage::Crediting, Standing::Crediting),
            (Stage::HoldingToAsk, Standing::HoldingARefund),
            (
                holding_for(Review::ChargeRefusedButMoved),
                Standing::HoldingARefusedCharge,
            ),
            (holding_for(Review::RefundRefused), Standing::HoldingARefund),
            (
                holding_for(Review::RefundUnconfirmed),
                Standing::HeldForARefund,
            ),
            (Stage::Asking { asked: 2 }, Standing::HeldForARefund),
            (Stage::Releasing, Standing::Releasing),
            (
                in_review_for(Review::ChargeRefusedButMoved),
                Standing::InReview(Hold::RefusedCharge),
            ),
            (
                in_review_for(Review::RefundRefused),
                Standing::InReview(Hold::RefundUnconfirmed),
            ),
            (
                in_review_for(Review::RefundUnconfirmed),
                Standing::InReview(Hold::RefundUnconfirmed),
            ),
            (Stage::Recharged, Standing::Credited),
            (Stage::Failed(Failure::DeadlinePassed), Standing::Failed),
            (Stage::RolledBack, Standing::RolledBack),
            (
                refused(LedgerStep::Credit),
                Standing::Refused(Asked::Credit),
            ),
            (refused(LedgerStep::Void), Standing::Refused(Asked::Void)),
            (
                refused(LedgerStep::Hold(Held::RefusedCharge)),
                Standing::Refused(Asked::Hold(Hold::RefusedCharge)),
            ),
            (
                refused(LedgerStep::Hold(Held::RefundUnconfirmed)),
                Standing::Refused(Asked::Hold(Hold::RefundUnconfirmed)),
            ),
            (
                refused(LedgerStep::Release(Held::RefusedCharge)),
                Standing::Refused(Asked::Release(Hold::RefusedCharge)),
            ),
            (
                refused(LedgerStep::Release(Held::RefundUnconfirmed)),
                Standing::Refused(Asked::Release(Hold::RefundUnconfirmed)),
            ),
        ] {
            assert_eq!(standing(&stage, NOT_REVIEWED), Ok(expected), "{stage:?}");
        }
    }

    #[test]
    fn only_a_stage_that_neither_the_saga_nor_a_person_moves_again_leaves_the_list_of_the_pass() {
        for (stage, moves_no_more) in [
            (Stage::CheckingMembership, false),
            (Stage::CheckingAccount, false),
            (Stage::Charging, false),
            (Stage::AskingAboutCharge, false),
            (Stage::Voiding(Failure::ChargeRefused), false),
            (Stage::VoidingBeforeRollback, false),
            (Stage::RollingBack { sent: 1 }, false),
            (Stage::Crediting, false),
            (Stage::HoldingToAsk, false),
            (holding_for(Review::ChargeRefusedButMoved), false),
            (holding_for(Review::RefundRefused), false),
            (holding_for(Review::RefundUnconfirmed), false),
            (Stage::Asking { asked: 2 }, false),
            (Stage::Releasing, false),
            (in_review_for(Review::ChargeRefusedButMoved), false),
            (in_review_for(Review::RefundRefused), false),
            (in_review_for(Review::RefundUnconfirmed), false),
            (Stage::Recharged, true),
            (Stage::Failed(Failure::DeadlinePassed), true),
            (Stage::Failed(Failure::RequestIdReused), true),
            (Stage::RolledBack, true),
            (refused(LedgerStep::Credit), true),
            (refused(LedgerStep::Void), true),
            (refused(LedgerStep::Hold(Held::RefusedCharge)), true),
            (refused(LedgerStep::Hold(Held::RefundUnconfirmed)), true),
            (refused(LedgerStep::Release(Held::RefusedCharge)), true),
            (refused(LedgerStep::Release(Held::RefundUnconfirmed)), true),
        ] {
            let standing = standing(&stage, NOT_REVIEWED).unwrap();
            assert_eq!(standing.moves_no_more(), moves_no_more, "{stage:?}");
        }
        use Resolution::{Charged, Refunded};
        for (stage, settling, settled, moves_no_more) in [
            (
                in_review_for(Review::RefundRefused),
                Some(Refunded),
                None,
                false,
            ),
            (
                in_review_for(Review::RefundRefused),
                Some(Charged),
                None,
                false,
            ),
            (Stage::Recharged, None, Some(Charged), true),
            (Stage::RolledBack, None, Some(Refunded), true),
        ] {
            let standing = standing(&stage, ReviewTrail { settling, settled }).unwrap();
            assert_eq!(standing.moves_no_more(), moves_no_more, "{stage:?}");
        }
    }

    #[test]
    fn a_review_settles_only_the_way_a_person_chose() {
        use Resolution::{Charged, Refunded};
        for (stage, settling, settled, expected) in [
            (
                in_review_for(Review::ChargeRefusedButMoved),
                Some(Refunded),
                None,
                Ok(Standing::Settling(Hold::RefusedCharge, Refunded)),
            ),
            (
                in_review(),
                Some(Charged),
                None,
                Ok(Standing::Settling(Hold::RefundUnconfirmed, Charged)),
            ),
            (
                in_review(),
                Some(Refunded),
                None,
                Ok(Standing::Settling(Hold::RefundUnconfirmed, Refunded)),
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
