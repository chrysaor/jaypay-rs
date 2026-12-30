pub const NOT_SENT: &str = "NOT_SENT";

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Returned {
    pub number: i64,
    pub request_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BatchEvidence {
    Outcome {
        outcome: BatchOutcome,
        number: i64,
    },
    NotSent,
    Return {
        movement_number: i64,
        returned: Returned,
    },
    Hold {
        number: i64,
        sent_back: SentBack,
        cancelled_number: Option<i64>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SentBack {
    Nothing,
    AwaitsReturn,
    BeyondTheReturn,
}

impl SentBack {
    pub const ALL: [Self; 3] = [Self::Nothing, Self::AwaitsReturn, Self::BeyondTheReturn];

    pub fn name(self) -> &'static str {
        match self {
            Self::Nothing => "NOTHING",
            Self::AwaitsReturn => "AWAITS_RETURN",
            Self::BeyondTheReturn => "BEYOND_THE_RETURN",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|sent_back| sent_back.name() == name)
    }

    pub fn keeps_the_batch_held(self, return_proven: bool) -> bool {
        match self {
            Self::Nothing => false,
            Self::AwaitsReturn => !return_proven,
            Self::BeyondTheReturn => true,
        }
    }
}

impl BatchEvidence {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Outcome { outcome, .. } => match outcome {
                BatchOutcome::Moved => "MOVEMENT",
                BatchOutcome::Refused { .. } => "REFUSAL",
                BatchOutcome::Cancelled => "CANCELLATION",
            },
            Self::NotSent => NOT_SENT,
            Self::Return { .. } => "RETURN",
            Self::Hold { .. } => "HOLD",
        }
    }

    pub fn number(&self) -> Option<i64> {
        match self {
            Self::Outcome { number, .. } => Some(*number),
            Self::Return { returned, .. } => Some(returned.number),
            Self::NotSent | Self::Hold { .. } => None,
        }
    }

    pub fn closes_as(&self) -> Option<&'static str> {
        match self {
            Self::Outcome { outcome, .. } => Some(outcome.closed_as()),
            Self::NotSent => Some(NOT_SENT),
            Self::Return { .. } | Self::Hold { .. } => None,
        }
    }

    pub fn of_the_account(&self) -> Option<bool> {
        match self {
            Self::Outcome { outcome, .. } => outcome.of_the_account(),
            Self::NotSent | Self::Return { .. } | Self::Hold { .. } => None,
        }
    }

    pub fn hold_number(&self) -> Option<i64> {
        match self {
            Self::Hold { number, .. } => Some(*number),
            Self::Outcome { .. } | Self::NotSent | Self::Return { .. } => None,
        }
    }

    pub fn sent_back(&self) -> Option<SentBack> {
        match self {
            Self::Hold { sent_back, .. } => Some(*sent_back),
            Self::Outcome { .. } | Self::NotSent | Self::Return { .. } => None,
        }
    }

    pub fn cancelled_number(&self) -> Option<i64> {
        match self {
            Self::Hold {
                cancelled_number, ..
            } => *cancelled_number,
            Self::Outcome { .. } | Self::NotSent | Self::Return { .. } => None,
        }
    }

    pub fn return_request_id(&self) -> Option<&str> {
        match self {
            Self::Return { returned, .. } => Some(&returned.request_id),
            Self::Outcome { .. } | Self::NotSent | Self::Hold { .. } => None,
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

    pub fn is_of_the_bank(self) -> bool {
        self != Self::PayoutsDoNotMatch
    }

    pub fn named(name: &str) -> Option<Self> {
        [
            Self::ToldByBanking,
            Self::AnotherOutcome,
            Self::NumberOfAnotherEvidence,
            Self::PayoutsDoNotMatch,
        ]
        .into_iter()
        .find(|because| because.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceVerdict {
    Known,
    Take,
    Hold(HeldBecause),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchKnown {
    pub closed: bool,
    pub outcome: Option<(BatchOutcome, i64)>,
    pub not_sent: bool,
    pub returned: Option<Returned>,
    pub held: Option<HeldBecause>,
}

impl BatchKnown {
    pub fn verdict(&self, told: &BatchEvidence) -> EvidenceVerdict {
        let (known, follows) = match told {
            BatchEvidence::Hold { .. } => {
                return EvidenceVerdict::Hold(HeldBecause::ToldByBanking);
            }
            BatchEvidence::Outcome { outcome, number } => {
                (self.outcome == Some((*outcome, *number)), !self.closed)
            }
            BatchEvidence::NotSent => (self.not_sent, !self.closed),
            BatchEvidence::Return {
                movement_number,
                returned,
            } => {
                let of_the_movement = self.outcome == Some((BatchOutcome::Moved, *movement_number));
                (
                    of_the_movement && self.returned.as_ref() == Some(returned),
                    of_the_movement && self.returned.is_none(),
                )
            }
        };
        if known {
            EvidenceVerdict::Known
        } else if follows && self.is_taken_beside_the_hold(told) {
            EvidenceVerdict::Take
        } else {
            EvidenceVerdict::Hold(HeldBecause::AnotherOutcome)
        }
    }

    fn is_taken_beside_the_hold(&self, told: &BatchEvidence) -> bool {
        match (told, self.held) {
            (_, None) | (BatchEvidence::Return { .. }, Some(_)) => true,
            (
                BatchEvidence::Outcome {
                    outcome: BatchOutcome::Moved,
                    ..
                },
                Some(because),
            ) => because == HeldBecause::ToldByBanking,
            (
                BatchEvidence::Outcome { .. } | BatchEvidence::NotSent | BatchEvidence::Hold { .. },
                Some(_),
            ) => false,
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
            returned: back(return_number),
        }
    }

    fn back(number: i64) -> Returned {
        Returned {
            number,
            request_id: "return-71".into(),
        }
    }

    fn after(told: &BatchEvidence) -> BatchKnown {
        let outcome = match told {
            BatchEvidence::Outcome { outcome, number } => Some((*outcome, *number)),
            BatchEvidence::NotSent => None,
            _ => panic!("{told:?} closes no batch"),
        };
        BatchKnown {
            closed: true,
            outcome,
            not_sent: *told == BatchEvidence::NotSent,
            ..BatchKnown::default()
        }
    }

    #[test]
    fn the_first_outcome_is_taken_its_repeat_is_known_and_another_holds() {
        let outcomes = [
            MOVED,
            CANCELLED,
            refused(true),
            refused(false),
            BatchEvidence::NotSent,
        ];
        for first in &outcomes {
            assert_eq!(BatchKnown::default().verdict(first), EvidenceVerdict::Take);
            for then in &outcomes {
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
        let moved = after(&MOVED);
        assert_eq!(moved.verdict(&returned(71, 72)), EvidenceVerdict::Take);
        let known_back = BatchKnown {
            returned: Some(back(72)),
            ..moved.clone()
        };
        assert_eq!(
            known_back.verdict(&returned(71, 72)),
            EvidenceVerdict::Known
        );
        assert_eq!(known_back.verdict(&MOVED), EvidenceVerdict::Known);
        let of_another_request = BatchEvidence::Return {
            movement_number: 71,
            returned: Returned {
                number: 72,
                request_id: "return-72".into(),
            },
        };
        for (known, told) in [
            (BatchKnown::default(), returned(71, 72)),
            (moved, returned(70, 72)),
            (known_back.clone(), returned(71, 73)),
            (known_back, of_another_request),
            (after(&CANCELLED), returned(71, 72)),
            (after(&BatchEvidence::NotSent), returned(71, 72)),
        ] {
            assert_eq!(
                known.verdict(&told),
                EvidenceVerdict::Hold(HeldBecause::AnotherOutcome)
            );
        }
    }

    #[test]
    fn a_held_batch_takes_the_return_of_its_movement_and_holds_again_for_all_else_it_is_told() {
        let told_again = EvidenceVerdict::Hold(HeldBecause::ToldByBanking);
        let contradicted = EvidenceVerdict::Hold(HeldBecause::AnotherOutcome);
        for because in [
            HeldBecause::ToldByBanking,
            HeldBecause::AnotherOutcome,
            HeldBecause::NumberOfAnotherEvidence,
            HeldBecause::PayoutsDoNotMatch,
        ] {
            let held = Some(because);
            let open = BatchKnown {
                held,
                ..BatchKnown::default()
            };
            let moved = BatchKnown {
                held,
                ..after(&MOVED)
            };
            for known in [&open, &moved] {
                for number in [1, 2] {
                    assert_eq!(
                        known.verdict(&BatchEvidence::Hold {
                            number,
                            sent_back: SentBack::Nothing,
                            cancelled_number: Some(71)
                        }),
                        told_again
                    );
                }
                for told in [
                    CANCELLED,
                    refused(true),
                    refused(false),
                    BatchEvidence::NotSent,
                    returned(70, 72),
                ] {
                    assert_eq!(known.verdict(&told), contradicted, "{told:?}");
                }
            }
            let undisputed = because == HeldBecause::ToldByBanking;
            assert_eq!(
                open.verdict(&MOVED),
                if undisputed {
                    EvidenceVerdict::Take
                } else {
                    contradicted
                },
                "{because:?}"
            );
            assert_eq!(moved.verdict(&MOVED), EvidenceVerdict::Known);
            assert_eq!(moved.verdict(&returned(71, 72)), EvidenceVerdict::Take);
            let known_back = BatchKnown {
                returned: Some(back(72)),
                ..moved.clone()
            };
            assert_eq!(
                known_back.verdict(&returned(71, 72)),
                EvidenceVerdict::Known
            );
            assert_eq!(known_back.verdict(&returned(71, 73)), contradicted);
        }
        assert_eq!(
            BatchKnown::default().verdict(&BatchEvidence::Hold {
                number: 1,
                sent_back: SentBack::Nothing,
                cancelled_number: None
            }),
            told_again
        );
    }
}
