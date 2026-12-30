use super::{BankDecision, BankLookup, TransferStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OldTransferProof {
    Moved,
    NotSent,
    Nothing,
}

impl OldTransferProof {
    pub fn name(self) -> &'static str {
        match self {
            Self::Moved => "MOVED",
            Self::NotSent => "NOT_SENT",
            Self::Nothing => "NOTHING",
        }
    }

    pub fn of(closed: bool, kept: Option<TransferStatus>, bank: Option<&BankLookup>) -> Self {
        let kept_as_moved = match kept {
            None => Some(false),
            Some(kept) => kept.moved_money(),
        };
        let the_bank_moved = match bank {
            None
            | Some(BankLookup::Received {
                decision: BankDecision::Accepted,
                money_moved: false,
            }) => None,
            Some(BankLookup::NeverReceived | BankLookup::Cancelled) => Some(false),
            Some(BankLookup::Received { money_moved, .. }) => Some(*money_moved),
        };
        match (kept_as_moved, the_bank_moved) {
            (Some(true), Some(true)) => Self::Moved,
            (Some(false), Some(false)) if closed => Self::NotSent,
            _ => Self::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Refusal, RefusalCode};

    fn received(accepted: bool, money_moved: bool) -> BankLookup {
        BankLookup::Received {
            decision: if accepted {
                BankDecision::Accepted
            } else {
                BankDecision::Refused(Refusal {
                    code: RefusalCode::Other,
                    message: "The bank refused".to_owned(),
                })
            },
            money_moved,
        }
    }

    const KEPT_AS_NOT_MOVED: [Option<TransferStatus>; 3] = [
        None,
        Some(TransferStatus::Failed),
        Some(TransferStatus::Cancelled),
    ];
    const KEPT_AS_MOVED: [Option<TransferStatus>; 2] = [
        Some(TransferStatus::Succeeded),
        Some(TransferStatus::RefusedButMoved),
    ];

    fn the_bank_did_not_move() -> [BankLookup; 3] {
        [
            BankLookup::NeverReceived,
            BankLookup::Cancelled,
            received(false, false),
        ]
    }

    #[test]
    fn nothing_was_sent_when_the_sender_is_closed_and_the_record_and_the_bank_both_say_so() {
        for kept in KEPT_AS_NOT_MOVED {
            for bank in the_bank_did_not_move() {
                assert_eq!(
                    OldTransferProof::of(true, kept, Some(&bank)),
                    OldTransferProof::NotSent,
                    "{kept:?} {bank:?}"
                );
            }
        }
    }

    #[test]
    fn while_the_sender_is_open_nothing_proves_that_a_transfer_was_not_sent() {
        for kept in KEPT_AS_NOT_MOVED {
            for bank in the_bank_did_not_move() {
                assert_eq!(
                    OldTransferProof::of(false, kept, Some(&bank)),
                    OldTransferProof::Nothing
                );
            }
        }
    }

    #[test]
    fn money_moved_when_the_record_and_the_bank_both_say_so() {
        for closed in [false, true] {
            for kept in KEPT_AS_MOVED {
                for accepted in [false, true] {
                    assert_eq!(
                        OldTransferProof::of(closed, kept, Some(&received(accepted, true))),
                        OldTransferProof::Moved
                    );
                }
            }
        }
    }

    #[test]
    fn a_bank_that_did_not_answer_a_transfer_it_still_processes_and_a_pending_record_prove_nothing()
    {
        for kept in KEPT_AS_NOT_MOVED.into_iter().chain(KEPT_AS_MOVED) {
            assert_eq!(
                OldTransferProof::of(true, kept, None),
                OldTransferProof::Nothing
            );
            assert_eq!(
                OldTransferProof::of(true, kept, Some(&received(true, false))),
                OldTransferProof::Nothing
            );
        }
        for bank in the_bank_did_not_move()
            .into_iter()
            .chain([received(true, true)])
        {
            assert_eq!(
                OldTransferProof::of(true, Some(TransferStatus::Pending), Some(&bank)),
                OldTransferProof::Nothing
            );
        }
    }

    #[test]
    fn a_record_and_a_bank_that_disagree_prove_nothing() {
        for kept in KEPT_AS_NOT_MOVED {
            assert_eq!(
                OldTransferProof::of(true, kept, Some(&received(true, true))),
                OldTransferProof::Nothing
            );
        }
        for kept in KEPT_AS_MOVED {
            for bank in the_bank_did_not_move() {
                assert_eq!(
                    OldTransferProof::of(true, kept, Some(&bank)),
                    OldTransferProof::Nothing
                );
            }
        }
    }
}
