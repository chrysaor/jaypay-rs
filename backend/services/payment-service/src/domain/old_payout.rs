use super::{LastPayout, PayoutStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum OldPayout {
    AttemptNotProved,
    MovedMoreThanOnce,
    EndsTheOldWay,
    ToHandOver,
    ToAskTheLedger,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Proved {
    Nothing,
    Moved,
    NotSent,
}

impl LastPayout {
    fn proved(self) -> Proved {
        match self.status {
            PayoutStatus::Unconfirmed | PayoutStatus::Processing | PayoutStatus::NeedsReview => {
                Proved::Nothing
            }
            PayoutStatus::Paid
            | PayoutStatus::PaidDespiteRefusal
            | PayoutStatus::ClosedAsPaid
            | PayoutStatus::ClosedButPaid => Proved::Moved,
            PayoutStatus::ClosedAsNotPaid if self.bank_silent_since_close => Proved::Nothing,
            PayoutStatus::NotSent | PayoutStatus::Refused | PayoutStatus::ClosedAsNotPaid => {
                Proved::NotSent
            }
        }
    }
}

impl OldPayout {
    pub const ALL: [OldPayout; 5] = [
        OldPayout::AttemptNotProved,
        OldPayout::MovedMoreThanOnce,
        OldPayout::EndsTheOldWay,
        OldPayout::ToHandOver,
        OldPayout::ToAskTheLedger,
    ];

    pub fn judged(attempts: &[Option<LastPayout>]) -> Self {
        let proved: Vec<Proved> = attempts
            .iter()
            .map(|attempt| attempt.map_or(Proved::Nothing, LastPayout::proved))
            .collect();
        let moved = proved.iter().filter(|one| **one == Proved::Moved).count();
        if proved.contains(&Proved::Nothing) {
            OldPayout::AttemptNotProved
        } else if moved > 1 {
            OldPayout::MovedMoreThanOnce
        } else if moved == 1 {
            OldPayout::EndsTheOldWay
        } else if proved.is_empty() {
            OldPayout::ToAskTheLedger
        } else {
            OldPayout::ToHandOver
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            OldPayout::AttemptNotProved => "ATTEMPT_NOT_PROVED",
            OldPayout::MovedMoreThanOnce => "MOVED_MORE_THAN_ONCE",
            OldPayout::EndsTheOldWay => "ENDS_THE_OLD_WAY",
            OldPayout::ToHandOver => "TO_HAND_OVER",
            OldPayout::ToAskTheLedger => "TO_ASK_THE_LEDGER",
        }
    }

    pub fn stops_the_cutover(self) -> bool {
        matches!(
            self,
            OldPayout::AttemptNotProved | OldPayout::MovedMoreThanOnce
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt(status: PayoutStatus) -> Option<LastPayout> {
        Some(LastPayout {
            status,
            bank_silent_since_close: false,
        })
    }

    fn closed_without_an_answer_of_the_bank() -> Option<LastPayout> {
        Some(LastPayout {
            status: PayoutStatus::ClosedAsNotPaid,
            bank_silent_since_close: true,
        })
    }

    const MOVED: [PayoutStatus; 4] = [
        PayoutStatus::Paid,
        PayoutStatus::PaidDespiteRefusal,
        PayoutStatus::ClosedAsPaid,
        PayoutStatus::ClosedButPaid,
    ];
    const NOT_SENT: [PayoutStatus; 3] = [
        PayoutStatus::NotSent,
        PayoutStatus::Refused,
        PayoutStatus::ClosedAsNotPaid,
    ];

    #[test]
    fn an_attempt_that_proves_nothing_stops_the_cutover_whatever_the_others_prove() {
        let unknown: Vec<_> = PayoutStatus::OPEN
            .into_iter()
            .map(attempt)
            .chain([closed_without_an_answer_of_the_bank(), None])
            .collect();
        for unknown in unknown {
            for others in [
                vec![],
                vec![attempt(PayoutStatus::NotSent)],
                vec![attempt(PayoutStatus::Paid)],
                vec![attempt(PayoutStatus::Paid), attempt(PayoutStatus::Paid)],
            ] {
                let mut attempts = others.clone();
                attempts.push(unknown);
                assert_eq!(OldPayout::judged(&attempts), OldPayout::AttemptNotProved);
                attempts.reverse();
                assert_eq!(OldPayout::judged(&attempts), OldPayout::AttemptNotProved);
            }
        }
    }

    #[test]
    fn money_that_moved_twice_stops_the_cutover() {
        for first in MOVED {
            for second in MOVED {
                assert_eq!(
                    OldPayout::judged(&[
                        attempt(first),
                        attempt(PayoutStatus::Refused),
                        attempt(second)
                    ]),
                    OldPayout::MovedMoreThanOnce
                );
            }
        }
    }

    #[test]
    fn one_movement_among_attempts_that_were_not_sent_ends_the_old_way() {
        for moved in MOVED {
            assert_eq!(
                OldPayout::judged(&[attempt(moved)]),
                OldPayout::EndsTheOldWay
            );
            for not_sent in NOT_SENT {
                assert_eq!(
                    OldPayout::judged(&[attempt(not_sent), attempt(moved), attempt(not_sent)]),
                    OldPayout::EndsTheOldWay
                );
            }
        }
    }

    #[test]
    fn attempts_that_were_all_proved_not_sent_are_handed_over() {
        for first in NOT_SENT {
            assert_eq!(OldPayout::judged(&[attempt(first)]), OldPayout::ToHandOver);
            for second in NOT_SENT {
                assert_eq!(
                    OldPayout::judged(&[attempt(first), attempt(second)]),
                    OldPayout::ToHandOver
                );
            }
        }
    }

    #[test]
    fn a_payment_without_an_attempt_is_not_handed_over_by_an_empty_list_but_asked_of_the_ledger() {
        assert_eq!(OldPayout::judged(&[]), OldPayout::ToAskTheLedger);
    }

    #[test]
    fn only_what_is_not_proved_or_moved_twice_stops_the_cutover() {
        let stops: Vec<_> = OldPayout::ALL
            .into_iter()
            .filter(|verdict| verdict.stops_the_cutover())
            .collect();
        assert_eq!(
            stops,
            [OldPayout::AttemptNotProved, OldPayout::MovedMoreThanOnce]
        );
    }
}
