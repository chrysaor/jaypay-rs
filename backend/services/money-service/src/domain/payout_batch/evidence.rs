#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchOutcome {
    Moved,
    Refused { of_the_account: bool },
    Cancelled,
}

impl BatchOutcome {
    pub fn closed_as(self) -> &'static str {
        match self {
            Self::Moved => "MOVED",
            Self::Refused { .. } => "REFUSED",
            Self::Cancelled => "CANCELLED",
        }
    }

    pub fn of_the_account(self) -> Option<bool> {
        match self {
            Self::Refused { of_the_account } => Some(of_the_account),
            Self::Moved | Self::Cancelled => None,
        }
    }

    pub fn read(closed_as: &str, of_the_account: Option<bool>) -> Option<Self> {
        match (closed_as, of_the_account) {
            ("MOVED", None) => Some(Self::Moved),
            ("REFUSED", Some(of_the_account)) => Some(Self::Refused { of_the_account }),
            ("CANCELLED", None) => Some(Self::Cancelled),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchEvidence {
    Outcome {
        outcome: BatchOutcome,
        number: i64,
    },
    Return {
        movement_number: i64,
        return_number: i64,
    },
    Hold,
}

impl BatchEvidence {
    pub fn kind(self) -> &'static str {
        match self {
            Self::Outcome { outcome, .. } => match outcome {
                BatchOutcome::Moved => "MOVEMENT",
                BatchOutcome::Refused { .. } => "REFUSAL",
                BatchOutcome::Cancelled => "CANCELLATION",
            },
            Self::Return { .. } => "RETURN",
            Self::Hold => "HOLD",
        }
    }

    pub fn number(self) -> Option<i64> {
        match self {
            Self::Outcome { number, .. } => Some(number),
            Self::Return { return_number, .. } => Some(return_number),
            Self::Hold => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldBecause {
    ToldByBanking,
    AnotherOutcome,
    NumberOfAnotherEvidence,
    PayoutsDoNotMatch,
}

impl HeldBecause {
    pub fn name(self) -> &'static str {
        match self {
            Self::ToldByBanking => "TOLD_BY_BANKING",
            Self::AnotherOutcome => "ANOTHER_OUTCOME",
            Self::NumberOfAnotherEvidence => "NUMBER_OF_ANOTHER_EVIDENCE",
            Self::PayoutsDoNotMatch => "PAYOUTS_DO_NOT_MATCH",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceVerdict {
    Known,
    Take,
    Hold(HeldBecause),
    Refuse,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatchKnown {
    pub closed: bool,
    pub outcome: Option<(BatchOutcome, i64)>,
    pub return_number: Option<i64>,
    pub held: bool,
}

impl BatchKnown {
    pub fn verdict(self, told: BatchEvidence) -> EvidenceVerdict {
        let (known, follows) = match told {
            BatchEvidence::Hold => {
                return if self.held {
                    EvidenceVerdict::Known
                } else {
                    EvidenceVerdict::Hold(HeldBecause::ToldByBanking)
                };
            }
            BatchEvidence::Outcome { outcome, number } => {
                (self.outcome == Some((outcome, number)), !self.closed)
            }
            BatchEvidence::Return {
                movement_number,
                return_number,
            } => {
                let of_the_movement = self.outcome == Some((BatchOutcome::Moved, movement_number));
                (
                    of_the_movement && self.return_number == Some(return_number),
                    of_the_movement && self.return_number.is_none(),
                )
            }
        };
        if known {
            EvidenceVerdict::Known
        } else if self.held {
            EvidenceVerdict::Refuse
        } else if follows {
            EvidenceVerdict::Take
        } else {
            EvidenceVerdict::Hold(HeldBecause::AnotherOutcome)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOVED: BatchEvidence = BatchEvidence::Outcome {
        outcome: BatchOutcome::Moved,
        number: 71,
    };
    const CANCELLED: BatchEvidence = BatchEvidence::Outcome {
        outcome: BatchOutcome::Cancelled,
        number: 71,
    };

    fn refused(of_the_account: bool) -> BatchEvidence {
        BatchEvidence::Outcome {
            outcome: BatchOutcome::Refused { of_the_account },
            number: 71,
        }
    }

    fn returned(movement_number: i64, return_number: i64) -> BatchEvidence {
        BatchEvidence::Return {
            movement_number,
            return_number,
        }
    }

    fn after(told: BatchEvidence) -> BatchKnown {
        let BatchEvidence::Outcome { outcome, number } = told else {
            panic!("{told:?} closes no batch");
        };
        BatchKnown {
            closed: true,
            outcome: Some((outcome, number)),
            ..BatchKnown::default()
        }
    }

    #[test]
    fn the_first_outcome_is_taken_its_repeat_is_known_and_another_holds() {
        let outcomes = [MOVED, CANCELLED, refused(true), refused(false)];
        for first in outcomes {
            assert_eq!(BatchKnown::default().verdict(first), EvidenceVerdict::Take);
            for then in outcomes {
                let expected = if first == then {
                    EvidenceVerdict::Known
                } else {
                    EvidenceVerdict::Hold(HeldBecause::AnotherOutcome)
                };
                assert_eq!(after(first).verdict(then), expected, "{first:?} {then:?}");
            }
        }
    }

    #[test]
    fn a_return_is_taken_once_after_the_movement_it_names() {
        let moved = after(MOVED);
        assert_eq!(moved.verdict(returned(71, 72)), EvidenceVerdict::Take);
        let back = BatchKnown {
            return_number: Some(72),
            ..moved
        };
        assert_eq!(back.verdict(returned(71, 72)), EvidenceVerdict::Known);
        assert_eq!(back.verdict(MOVED), EvidenceVerdict::Known);
        for (known, told) in [
            (BatchKnown::default(), returned(71, 72)),
            (moved, returned(70, 72)),
            (back, returned(71, 73)),
            (after(CANCELLED), returned(71, 72)),
        ] {
            assert_eq!(
                known.verdict(told),
                EvidenceVerdict::Hold(HeldBecause::AnotherOutcome)
            );
        }
    }

    #[test]
    fn a_held_batch_knows_what_it_took_and_refuses_the_rest() {
        let open = BatchKnown {
            held: true,
            ..BatchKnown::default()
        };
        let moved = BatchKnown {
            held: true,
            ..after(MOVED)
        };
        assert_eq!(
            BatchKnown::default().verdict(BatchEvidence::Hold),
            EvidenceVerdict::Hold(HeldBecause::ToldByBanking)
        );
        for held in [open, moved] {
            assert_eq!(held.verdict(BatchEvidence::Hold), EvidenceVerdict::Known);
            assert_eq!(held.verdict(CANCELLED), EvidenceVerdict::Refuse);
            assert_eq!(held.verdict(returned(71, 72)), EvidenceVerdict::Refuse);
        }
        assert_eq!(open.verdict(MOVED), EvidenceVerdict::Refuse);
        assert_eq!(moved.verdict(MOVED), EvidenceVerdict::Known);
    }
}
