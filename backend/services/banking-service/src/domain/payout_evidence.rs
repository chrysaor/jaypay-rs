use super::{AccountRefusal, BankDecision, BankLookup, RefusalCode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutEvidence {
    Movement,
    Refusal,
    Cancellation,
    Return,
    Hold,
}

impl PayoutEvidence {
    pub const ALL: [Self; 5] = [
        Self::Movement,
        Self::Refusal,
        Self::Cancellation,
        Self::Return,
        Self::Hold,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Movement => "MOVEMENT",
            Self::Refusal => "REFUSAL",
            Self::Cancellation => "CANCELLATION",
            Self::Return => "RETURN",
            Self::Hold => "HOLD",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldCause {
    BankAnswer,
    NoLongerProven,
    RefusedByTheLedger,
    ReturnNotProven,
    BookingCorrected,
    CancelAsked,
}

impl HoldCause {
    pub fn name(self) -> &'static str {
        match self {
            Self::BankAnswer => "BANK_ANSWER",
            Self::NoLongerProven => "NO_LONGER_PROVEN",
            Self::RefusedByTheLedger => "REFUSED_BY_THE_LEDGER",
            Self::ReturnNotProven => "RETURN_NOT_PROVEN",
            Self::BookingCorrected => "BOOKING_CORRECTED",
            Self::CancelAsked => "CANCEL_ASKED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceStep {
    Nothing,
    Prove(PayoutEvidence),
    Hold,
}

pub fn after_an_answer(
    queued: Option<PayoutEvidence>,
    answer: Option<&BankLookup>,
) -> EvidenceStep {
    let Some(answer) = answer else {
        return EvidenceStep::Nothing;
    };
    let told = match answer {
        BankLookup::Cancelled => PayoutEvidence::Cancellation,
        BankLookup::Received {
            decision: BankDecision::Accepted,
            money_moved: true,
        } => PayoutEvidence::Movement,
        BankLookup::Received {
            decision: BankDecision::Refused(_),
            money_moved: false,
        } => PayoutEvidence::Refusal,
        BankLookup::Received {
            decision: BankDecision::Refused(_),
            money_moved: true,
        } => return EvidenceStep::Hold,
        BankLookup::NeverReceived
        | BankLookup::Received {
            decision: BankDecision::Accepted,
            money_moved: false,
        } => {
            return match queued {
                None | Some(PayoutEvidence::Movement) => EvidenceStep::Nothing,
                Some(_) => EvidenceStep::Hold,
            };
        }
    };
    match queued {
        Some(before) if before != told => EvidenceStep::Hold,
        _ => EvidenceStep::Prove(told),
    }
}

pub fn refusals_of_the_account() -> Vec<&'static str> {
    RefusalCode::ALL
        .into_iter()
        .filter(|code| AccountRefusal::of_a_transfer(*code).is_some())
        .map(RefusalCode::name)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        super::Refusal,
        EvidenceStep::{Hold, Nothing, Prove},
        PayoutEvidence::{Cancellation, Movement},
        *,
    };

    fn received(refused: bool, money_moved: bool) -> BankLookup {
        BankLookup::Received {
            decision: if refused {
                BankDecision::Refused(Refusal {
                    code: RefusalCode::Other,
                    message: String::new(),
                })
            } else {
                BankDecision::Accepted
            },
            money_moved,
        }
    }

    #[test]
    fn the_first_outcome_is_proven_and_another_one_after_it_holds_the_batch() {
        let outcomes = [
            (received(false, true), Movement),
            (received(true, false), PayoutEvidence::Refusal),
            (BankLookup::Cancelled, Cancellation),
        ];
        for (answer, told) in &outcomes {
            assert_eq!(after_an_answer(None, Some(answer)), Prove(*told));
            for (_, before) in &outcomes {
                let step = after_an_answer(Some(*before), Some(answer));
                assert_eq!(step, if before == told { Prove(*told) } else { Hold });
            }
        }
    }

    #[test]
    fn a_refusal_that_moved_the_money_always_holds_and_a_lost_answer_never_does() {
        for queued in [None, Some(Movement), Some(Cancellation)] {
            assert_eq!(after_an_answer(queued, Some(&received(true, true))), Hold);
            assert_eq!(after_an_answer(queued, None), Nothing);
        }
    }

    #[test]
    fn an_open_answer_contradicts_a_closed_batch_only() {
        for answer in [BankLookup::NeverReceived, received(false, false)] {
            assert_eq!(after_an_answer(None, Some(&answer)), Nothing);
            assert_eq!(after_an_answer(Some(Movement), Some(&answer)), Nothing);
            assert_eq!(after_an_answer(Some(Cancellation), Some(&answer)), Hold);
        }
    }

    #[test]
    fn the_account_is_the_reason_of_three_refusals() {
        assert_eq!(
            refusals_of_the_account(),
            ["NO_SUCH_ACCOUNT", "ACCOUNT_SUSPENDED", "HOLDER_MISMATCH"]
        );
    }
}
