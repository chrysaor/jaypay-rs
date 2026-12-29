use jaypay_business_zone::{HolidaysNotListed, banking_day_after};
use time::Date;

use super::SentBack;

const BANKING_DAYS_OF_STATEMENTS_AFTER_THE_LAST_WORD: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unmet {
    OutcomeNotProven,
    MovementNotOnTheStatement,
    ReturnNotOnTheStatement,
    StatementNotComplete,
    BankHolidaysNotListed,
    RequestOnTheStatement,
    ReturnNotProven,
    PaymentsStopped,
}

impl Unmet {
    pub fn name(self) -> &'static str {
        match self {
            Self::OutcomeNotProven => "OUTCOME_NOT_PROVEN",
            Self::MovementNotOnTheStatement => "MOVEMENT_NOT_ON_THE_STATEMENT",
            Self::ReturnNotOnTheStatement => "RETURN_NOT_ON_THE_STATEMENT",
            Self::StatementNotComplete => "STATEMENT_NOT_COMPLETE",
            Self::BankHolidaysNotListed => "BANK_HOLIDAYS_NOT_LISTED",
            Self::RequestOnTheStatement => "REQUEST_ON_THE_STATEMENT",
            Self::ReturnNotProven => "RETURN_NOT_PROVEN",
            Self::PaymentsStopped => "PAYMENTS_STOPPED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatementDays {
    pub from: Date,
    pub through: Date,
}

impl StatementDays {
    pub fn of_a_batch_that_did_not_move(
        granted_on: Date,
        last_held_on: Date,
    ) -> Result<Self, HolidaysNotListed> {
        Ok(Self {
            from: granted_on,
            through: banking_day_after(
                granted_on.max(last_held_on),
                BANKING_DAYS_OF_STATEMENTS_AFTER_THE_LAST_WORD,
            )?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Statements {
    Taken,
    NotTaken,
    HolidaysNotListed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnTheStatements {
    Moved {
        movement_matched: bool,
        return_matched: Option<bool>,
    },
    NotMoved {
        statements: Statements,
        names_the_request: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldBatch {
    pub proven: Option<OnTheStatements>,
    pub sent_back_as_banking_last_said: SentBack,
    pub return_proven: bool,
    pub payments_stopped: bool,
}

impl HeldBatch {
    pub fn unmet(&self) -> Vec<Unmet> {
        let of_the_outcome = match self.proven {
            None => vec![Unmet::OutcomeNotProven],
            Some(OnTheStatements::Moved {
                movement_matched,
                return_matched,
            }) => [
                (!movement_matched).then_some(Unmet::MovementNotOnTheStatement),
                (return_matched == Some(false)).then_some(Unmet::ReturnNotOnTheStatement),
            ]
            .into_iter()
            .flatten()
            .collect(),
            Some(OnTheStatements::NotMoved {
                statements,
                names_the_request,
            }) => [
                match statements {
                    Statements::Taken => None,
                    Statements::NotTaken => Some(Unmet::StatementNotComplete),
                    Statements::HolidaysNotListed => Some(Unmet::BankHolidaysNotListed),
                },
                names_the_request.then_some(Unmet::RequestOnTheStatement),
            ]
            .into_iter()
            .flatten()
            .collect(),
        };
        let return_not_proven = self
            .sent_back_as_banking_last_said
            .keeps_the_batch_held(self.return_proven);
        of_the_outcome
            .into_iter()
            .chain(return_not_proven.then_some(Unmet::ReturnNotProven))
            .chain(self.payments_stopped.then_some(Unmet::PaymentsStopped))
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub through_hold: i64,
}

impl Seen {
    pub fn is_all_of(self, last_hold: Option<i64>) -> bool {
        last_hold == Some(self.through_hold)
    }
}

#[cfg(test)]
mod tests {
    use time::Month::{self, *};

    use super::*;

    fn held(proven: Option<OnTheStatements>) -> HeldBatch {
        HeldBatch {
            proven,
            sent_back_as_banking_last_said: SentBack::Nothing,
            return_proven: false,
            payments_stopped: false,
        }
    }

    fn moved(movement_matched: bool, return_matched: Option<bool>) -> HeldBatch {
        HeldBatch {
            return_proven: return_matched.is_some(),
            ..held(Some(OnTheStatements::Moved {
                movement_matched,
                return_matched,
            }))
        }
    }

    fn not_moved(statements: Statements, names_the_request: bool) -> HeldBatch {
        held(Some(OnTheStatements::NotMoved {
            statements,
            names_the_request,
        }))
    }

    fn day(year: i32, month: Month, day: u8) -> Date {
        Date::from_calendar_date(year, month, day).unwrap()
    }

    #[test]
    fn a_batch_that_moved_needs_its_movement_and_its_return_on_a_statement() {
        assert_eq!(moved(true, None).unmet(), []);
        assert_eq!(moved(true, Some(true)).unmet(), []);
        assert_eq!(
            moved(false, None).unmet(),
            [Unmet::MovementNotOnTheStatement]
        );
        assert_eq!(
            moved(true, Some(false)).unmet(),
            [Unmet::ReturnNotOnTheStatement]
        );
        assert_eq!(
            moved(false, Some(false)).unmet(),
            [
                Unmet::MovementNotOnTheStatement,
                Unmet::ReturnNotOnTheStatement
            ]
        );
    }

    #[test]
    fn a_batch_that_did_not_move_needs_every_statement_and_none_that_names_it() {
        assert_eq!(not_moved(Statements::Taken, false).unmet(), []);
        assert_eq!(
            not_moved(Statements::NotTaken, false).unmet(),
            [Unmet::StatementNotComplete]
        );
        assert_eq!(
            not_moved(Statements::HolidaysNotListed, false).unmet(),
            [Unmet::BankHolidaysNotListed]
        );
        assert_eq!(
            not_moved(Statements::Taken, true).unmet(),
            [Unmet::RequestOnTheStatement]
        );
        assert_eq!(
            not_moved(Statements::NotTaken, true).unmet(),
            [Unmet::StatementNotComplete, Unmet::RequestOnTheStatement]
        );
    }

    fn said(sent_back: SentBack, batch: HeldBatch) -> HeldBatch {
        HeldBatch {
            sent_back_as_banking_last_said: sent_back,
            ..batch
        }
    }

    #[test]
    fn money_that_banking_last_said_awaits_its_return_is_unmet_until_the_return_is_proven() {
        let awaits = |batch| said(SentBack::AwaitsReturn, batch);
        assert_eq!(awaits(moved(true, None)).unmet(), [Unmet::ReturnNotProven]);
        assert_eq!(
            awaits(not_moved(Statements::Taken, false)).unmet(),
            [Unmet::ReturnNotProven]
        );
        assert_eq!(
            awaits(held(None)).unmet(),
            [Unmet::OutcomeNotProven, Unmet::ReturnNotProven]
        );
        assert_eq!(awaits(moved(true, Some(true))).unmet(), []);
        assert_eq!(
            awaits(moved(true, Some(false))).unmet(),
            [Unmet::ReturnNotOnTheStatement]
        );
    }

    #[test]
    fn money_that_banking_last_said_is_beyond_the_return_is_unmet_though_a_return_is_proven() {
        let beyond = |batch| said(SentBack::BeyondTheReturn, batch);
        assert_eq!(beyond(moved(true, None)).unmet(), [Unmet::ReturnNotProven]);
        assert_eq!(
            beyond(moved(true, Some(true))).unmet(),
            [Unmet::ReturnNotProven]
        );
        assert_eq!(
            beyond(moved(true, Some(false))).unmet(),
            [Unmet::ReturnNotOnTheStatement, Unmet::ReturnNotProven]
        );
        assert_eq!(said(SentBack::Nothing, moved(true, Some(true))).unmet(), []);
    }

    #[test]
    fn the_statements_of_a_batch_that_did_not_move_end_two_banking_days_after_the_last_word() {
        let days = StatementDays::of_a_batch_that_did_not_move;
        assert_eq!(
            days(day(2027, January, 18), day(2027, January, 18)),
            Ok(StatementDays {
                from: day(2027, January, 18),
                through: day(2027, January, 20)
            })
        );
        assert_eq!(
            days(day(2027, January, 14), day(2027, January, 15)),
            Ok(StatementDays {
                from: day(2027, January, 14),
                through: day(2027, January, 19)
            })
        );
        assert_eq!(
            days(day(2027, January, 18), day(2027, January, 11)),
            Ok(StatementDays {
                from: day(2027, January, 18),
                through: day(2027, January, 20)
            })
        );
        assert_eq!(
            days(day(2027, December, 30), day(2027, December, 31)),
            Err(HolidaysNotListed { year: 2028 })
        );
    }

    #[test]
    fn no_outcome_and_stopped_payments_are_unmet_whatever_else_holds() {
        let open = HeldBatch {
            payments_stopped: true,
            ..held(None)
        };
        assert_eq!(
            open.unmet(),
            [Unmet::OutcomeNotProven, Unmet::PaymentsStopped]
        );
        let stopped = HeldBatch {
            payments_stopped: true,
            ..moved(true, None)
        };
        assert_eq!(stopped.unmet(), [Unmet::PaymentsStopped]);
    }

    #[test]
    fn a_release_covers_only_the_holds_its_requester_saw() {
        let seen = Seen { through_hold: 2 };
        assert!(seen.is_all_of(Some(2)));
        for last in [None, Some(1), Some(3)] {
            assert!(!seen.is_all_of(last));
        }
    }
}
