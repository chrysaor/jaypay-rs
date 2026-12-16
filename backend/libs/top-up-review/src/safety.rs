use crate::evidence::RefundObserved;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Entered {
    RefundUnconfirmed,
    RefundRefused,
    ChargeRefusedButMoved,
}

impl Entered {
    pub const ALL: [Self; 3] = [
        Self::RefundUnconfirmed,
        Self::RefundRefused,
        Self::ChargeRefusedButMoved,
    ];

    pub fn asked_the_bank_to_refund(self) -> bool {
        match self {
            Self::RefundUnconfirmed | Self::RefundRefused => true,
            Self::ChargeRefusedButMoved => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RefundSafety {
    NeverRequested,
    Unknown,
    TerminalNoRefund,
    RollbackCompleted,
    Conflict,
}

impl RefundSafety {
    pub const ALL: [Self; 5] = [
        Self::NeverRequested,
        Self::Unknown,
        Self::TerminalNoRefund,
        Self::RollbackCompleted,
        Self::Conflict,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::NeverRequested => "NEVER_REQUESTED",
            Self::Unknown => "UNKNOWN",
            Self::TerminalNoRefund => "TERMINAL_NO_REFUND",
            Self::RollbackCompleted => "ROLLBACK_COMPLETED",
            Self::Conflict => "CONFLICT",
        }
    }
}

pub fn refund_safety(
    entered: Entered,
    observed: impl IntoIterator<Item = RefundObserved>,
) -> RefundSafety {
    let (mut any, mut completed, mut ended_without_money, mut unrecognized) =
        (false, false, false, false);
    for observed in observed {
        any = true;
        completed |= observed.completes_the_rollback();
        ended_without_money |= observed.ends_the_refund_without_money();
        unrecognized |= observed == RefundObserved::Unrecognized;
    }
    match (completed, ended_without_money) {
        (true, true) => RefundSafety::Conflict,
        (true, false) => RefundSafety::RollbackCompleted,
        (false, _) if unrecognized => RefundSafety::Unknown,
        (false, true) => RefundSafety::TerminalNoRefund,
        (false, false) if any || entered.asked_the_bank_to_refund() => RefundSafety::Unknown,
        (false, false) => RefundSafety::NeverRequested,
    }
}

#[cfg(test)]
mod tests {
    use super::{Entered::*, RefundSafety::*, *};
    use crate::evidence::RefundObserved::*;

    #[test]
    fn the_table_of_what_was_observed_and_what_it_means() {
        let table: [(Entered, &[RefundObserved], RefundSafety); 24] = [
            (RefundUnconfirmed, &[], Unknown),
            (RefundRefused, &[], Unknown),
            (ChargeRefusedButMoved, &[], NeverRequested),
            (ChargeRefusedButMoved, &[Requested], Unknown),
            (ChargeRefusedButMoved, &[Requested, NotAnswered], Unknown),
            (ChargeRefusedButMoved, &[Requested, Unconfirmed], Unknown),
            (
                ChargeRefusedButMoved,
                &[Requested, Refused],
                TerminalNoRefund,
            ),
            (
                ChargeRefusedButMoved,
                &[Requested, Finished],
                RollbackCompleted,
            ),
            (RefundUnconfirmed, &[Unconfirmed], Unknown),
            (RefundUnconfirmed, &[NotAnswered], Unknown),
            (RefundUnconfirmed, &[RefusedUnproven], Unknown),
            (RefundRefused, &[RefusedUnproven, RefusedUnproven], Unknown),
            (RefundUnconfirmed, &[Refused], TerminalNoRefund),
            (RefundRefused, &[Refused], TerminalNoRefund),
            (RefundUnconfirmed, &[Refused, Requested], TerminalNoRefund),
            (RefundUnconfirmed, &[Refused, Unconfirmed], TerminalNoRefund),
            (RefundUnconfirmed, &[Refused, NotAnswered], TerminalNoRefund),
            (RefundUnconfirmed, &[Finished], RollbackCompleted),
            (
                RefundUnconfirmed,
                &[Finished, Unconfirmed, NotAnswered],
                RollbackCompleted,
            ),
            (
                RefundUnconfirmed,
                &[Finished, Unrecognized],
                RollbackCompleted,
            ),
            (RefundUnconfirmed, &[Finished, Refused], Conflict),
            (
                RefundUnconfirmed,
                &[Refused, Finished, Unrecognized],
                Conflict,
            ),
            (RefundUnconfirmed, &[Unrecognized], Unknown),
            (RefundUnconfirmed, &[Unrecognized, Refused], Unknown),
        ];
        for (entered, observed, safety) in table {
            assert_eq!(
                refund_safety(entered, observed.iter().copied()),
                safety,
                "{entered:?} {observed:?}"
            );
        }
    }
}
