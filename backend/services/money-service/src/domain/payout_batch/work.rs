use super::{BatchEvidence, BatchOutcome};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchWork {
    Confirmation,
    Reversal,
    Release,
}

impl BatchWork {
    pub fn name(self) -> &'static str {
        match self {
            Self::Confirmation => "CONFIRMATION",
            Self::Reversal => "REVERSAL",
            Self::Release => "RELEASE",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Confirmation, Self::Reversal, Self::Release]
            .into_iter()
            .find(|work| work.name() == name)
    }

    pub fn after(told: &BatchEvidence) -> Option<Self> {
        match told {
            BatchEvidence::Outcome { outcome, .. } => Some(match outcome {
                BatchOutcome::Moved => Self::Confirmation,
                BatchOutcome::Refused { .. } | BatchOutcome::Cancelled => Self::Release,
            }),
            BatchEvidence::Return { .. } => Some(Self::Reversal),
            BatchEvidence::Hold { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    Not,
    AsExpected,
    Otherwise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaymentSeen {
    pub as_granted: bool,
    pub released: bool,
    pub confirmation: Kept,
    pub command: Kept,
    pub reversal: Kept,
}

impl PaymentSeen {
    pub fn is_untouched(self) -> bool {
        self.as_granted
            && !self.released
            && (self.confirmation, self.command, self.reversal) == (Kept::Not, Kept::Not, Kept::Not)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaymentStep {
    Write,
    Written,
    Differs,
}

impl BatchWork {
    pub fn step(self, seen: PaymentSeen) -> PaymentStep {
        use Kept::{AsExpected, Not};
        let kept = (seen.confirmation, seen.command, seen.reversal);
        match (self, seen.as_granted, seen.released, kept) {
            (Self::Confirmation, true, false, (Not, Not, Not))
            | (Self::Reversal, true, false, (AsExpected, AsExpected, Not))
            | (Self::Release, true, false, (Not, Not, Not)) => PaymentStep::Write,
            (Self::Confirmation, true, false, (AsExpected, AsExpected, Not))
            | (Self::Reversal, true, false, (AsExpected, AsExpected, AsExpected))
            | (Self::Release, true, true, (Not, Not, Not)) => PaymentStep::Written,
            _ => PaymentStep::Differs,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub through: i64,
    pub payments: i64,
    pub amount: i64,
}

impl Progress {
    pub fn past(self, payment_id: i64, sent: i64) -> Option<Self> {
        (payment_id > self.through && sent > 0).then_some(())?;
        Some(Self {
            through: payment_id,
            payments: self.payments.checked_add(1)?,
            amount: self.amount.checked_add(sent)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoppedBecause {
    PaymentDiffers { payment_id: i64 },
    TotalDiffers,
}

impl StoppedBecause {
    pub fn name(self) -> &'static str {
        match self {
            Self::PaymentDiffers { .. } => "PAYMENT_DIFFERS",
            Self::TotalDiffers => "TOTAL_DIFFERS",
        }
    }

    pub fn payment_id(self) -> Option<i64> {
        match self {
            Self::PaymentDiffers { payment_id } => Some(payment_id),
            Self::TotalDiffers => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEPT: [Kept; 3] = [Kept::Not, Kept::AsExpected, Kept::Otherwise];

    fn every_payment() -> impl Iterator<Item = PaymentSeen> {
        [true, false]
            .into_iter()
            .flat_map(|as_granted| [true, false].map(|released| (as_granted, released)))
            .flat_map(|of| KEPT.map(|confirmation| (of, confirmation)))
            .flat_map(|of| KEPT.map(|command| (of, command)))
            .flat_map(|of| KEPT.map(|reversal| (of, reversal)))
            .map(
                |((((as_granted, released), confirmation), command), reversal)| PaymentSeen {
                    as_granted,
                    released,
                    confirmation,
                    command,
                    reversal,
                },
            )
    }

    #[test]
    fn each_work_writes_from_one_state_finds_one_written_and_stops_at_every_other() {
        let seen = |released, [confirmation, command, reversal]: [Kept; 3]| PaymentSeen {
            as_granted: true,
            released,
            confirmation,
            command,
            reversal,
        };
        use Kept::{AsExpected as Is, Not};
        for (work, writes, written) in [
            (
                BatchWork::Confirmation,
                seen(false, [Not, Not, Not]),
                seen(false, [Is, Is, Not]),
            ),
            (
                BatchWork::Reversal,
                seen(false, [Is, Is, Not]),
                seen(false, [Is, Is, Is]),
            ),
            (
                BatchWork::Release,
                seen(false, [Not, Not, Not]),
                seen(true, [Not, Not, Not]),
            ),
        ] {
            for payment in every_payment() {
                let expected = if payment == writes {
                    PaymentStep::Write
                } else if payment == written {
                    PaymentStep::Written
                } else {
                    PaymentStep::Differs
                };
                assert_eq!(work.step(payment), expected, "{work:?} {payment:?}");
            }
        }
    }

    #[test]
    fn progress_goes_only_to_a_later_payment_of_some_amount() {
        let at = Progress {
            through: 20,
            payments: 2,
            amount: 300,
        };
        assert_eq!(
            at.past(30, 50),
            Some(Progress {
                through: 30,
                payments: 3,
                amount: 350
            })
        );
        for (payment_id, sent) in [(20, 50), (10, 50), (30, 0), (30, -1), (30, i64::MAX)] {
            assert_eq!(at.past(payment_id, sent), None);
        }
    }
}
