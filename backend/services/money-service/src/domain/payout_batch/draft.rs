use super::{BatchStanding, BatchVerdict, BatchWaits};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DroppedBecause {
    DayPassed,
    Blocked,
    Waits(BatchWaits),
}

impl DroppedBecause {
    pub fn name(self) -> &'static str {
        match self {
            Self::DayPassed => "DAY_PASSED",
            Self::Blocked => "BLOCKED",
            Self::Waits(reason) => reason.name(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftVerdict {
    Seal,
    Drop(DroppedBecause),
    Differs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WholeDraft {
    pub payments: i64,
    pub amount: i64,
    pub of_payments: i64,
    pub of_amount: i64,
    pub of_today: bool,
    pub gate_open: bool,
}

impl WholeDraft {
    pub fn is_whole(self) -> bool {
        (self.payments, self.amount) == (self.of_payments, self.of_amount)
    }

    pub fn verdict(self, standing: BatchStanding) -> DraftVerdict {
        if !self.is_whole() {
            return DraftVerdict::Differs;
        }
        if !self.of_today {
            return DraftVerdict::Drop(DroppedBecause::DayPassed);
        }
        if !self.gate_open {
            return DraftVerdict::Drop(DroppedBecause::Blocked);
        }
        match standing.verdict() {
            BatchVerdict::Ready { amount } if amount == self.amount => DraftVerdict::Seal,
            BatchVerdict::Waits { reason, .. } => DraftVerdict::Drop(DroppedBecause::Waits(reason)),
            BatchVerdict::Ready { .. } | BatchVerdict::NothingToSend => DraftVerdict::Differs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: WholeDraft = WholeDraft {
        payments: 2,
        amount: 100,
        of_payments: 2,
        of_amount: 100,
        of_today: true,
        gate_open: true,
    };
    const OPEN: BatchStanding = BatchStanding {
        payments: 2,
        recorded: 100,
        coming: 0,
        receivable: 0,
        maximum: 100,
        held: false,
        last_unfinished: false,
        refused_for_this_account: false,
        returned: None,
        of_another_incarnation: false,
    };

    #[test]
    fn a_whole_draft_of_today_is_sealed_while_a_batch_could_still_be_made() {
        assert_eq!(WHOLE.verdict(OPEN), DraftVerdict::Seal);
    }

    #[test]
    fn a_draft_that_lacks_a_payment_or_an_amount_is_never_sealed_or_dropped() {
        for part in [
            WholeDraft {
                payments: 1,
                ..WHOLE
            },
            WholeDraft {
                amount: 99,
                ..WHOLE
            },
            WholeDraft {
                payments: 3,
                of_today: false,
                gate_open: false,
                ..WHOLE
            },
        ] {
            assert_eq!(part.verdict(OPEN), DraftVerdict::Differs, "{part:?}");
        }
    }

    #[test]
    fn a_draft_is_dropped_for_whatever_would_keep_a_batch_from_being_made_now() {
        let late = WholeDraft {
            of_today: false,
            gate_open: false,
            ..WHOLE
        };
        assert_eq!(
            late.verdict(OPEN),
            DraftVerdict::Drop(DroppedBecause::DayPassed)
        );
        let stopped = WholeDraft {
            gate_open: false,
            ..WHOLE
        };
        assert_eq!(
            stopped.verdict(OPEN),
            DraftVerdict::Drop(DroppedBecause::Blocked)
        );
        for (standing, reason) in [
            (BatchStanding { held: true, ..OPEN }, "HELD_BY_EVIDENCE"),
            (
                BatchStanding {
                    last_unfinished: true,
                    ..OPEN
                },
                "LAST_BATCH_UNFINISHED",
            ),
            (
                BatchStanding {
                    of_another_incarnation: true,
                    ..OPEN
                },
                "OF_ANOTHER_INCARNATION",
            ),
            (
                BatchStanding {
                    receivable: 101,
                    ..OPEN
                },
                "OWES_MORE",
            ),
            (
                BatchStanding {
                    refused_for_this_account: true,
                    ..OPEN
                },
                "NEW_ACCOUNT_NEEDED",
            ),
            (BatchStanding { maximum: 0, ..OPEN }, "LIMIT_NOT_APPROVED"),
            (
                BatchStanding {
                    maximum: 99,
                    ..OPEN
                },
                "OVER_THE_MAXIMUM",
            ),
        ] {
            let DraftVerdict::Drop(because) = WHOLE.verdict(standing) else {
                panic!("{standing:?} is not dropped");
            };
            assert_eq!(because.name(), reason);
        }
    }
}
