#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unmet {
    OutcomeNotProven,
    MovementNotOnTheStatement,
    ReturnNotOnTheStatement,
    StatementNotComplete,
    RequestOnTheStatement,
    PaymentsStopped,
}

impl Unmet {
    pub fn name(self) -> &'static str {
        match self {
            Self::OutcomeNotProven => "OUTCOME_NOT_PROVEN",
            Self::MovementNotOnTheStatement => "MOVEMENT_NOT_ON_THE_STATEMENT",
            Self::ReturnNotOnTheStatement => "RETURN_NOT_ON_THE_STATEMENT",
            Self::StatementNotComplete => "STATEMENT_NOT_COMPLETE",
            Self::RequestOnTheStatement => "REQUEST_ON_THE_STATEMENT",
            Self::PaymentsStopped => "PAYMENTS_STOPPED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnTheStatements {
    Moved {
        movement_matched: bool,
        return_matched: Option<bool>,
    },
    NotMoved {
        every_day_taken: bool,
        names_the_request: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldBatch {
    pub proven: Option<OnTheStatements>,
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
                every_day_taken,
                names_the_request,
            }) => [
                (!every_day_taken).then_some(Unmet::StatementNotComplete),
                names_the_request.then_some(Unmet::RequestOnTheStatement),
            ]
            .into_iter()
            .flatten()
            .collect(),
        };
        of_the_outcome
            .into_iter()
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
    use super::*;

    fn moved(movement_matched: bool, return_matched: Option<bool>) -> HeldBatch {
        HeldBatch {
            proven: Some(OnTheStatements::Moved {
                movement_matched,
                return_matched,
            }),
            payments_stopped: false,
        }
    }

    fn not_moved(every_day_taken: bool, names_the_request: bool) -> HeldBatch {
        HeldBatch {
            proven: Some(OnTheStatements::NotMoved {
                every_day_taken,
                names_the_request,
            }),
            payments_stopped: false,
        }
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
        assert_eq!(not_moved(true, false).unmet(), []);
        assert_eq!(
            not_moved(false, false).unmet(),
            [Unmet::StatementNotComplete]
        );
        assert_eq!(
            not_moved(true, true).unmet(),
            [Unmet::RequestOnTheStatement]
        );
        assert_eq!(
            not_moved(false, true).unmet(),
            [Unmet::StatementNotComplete, Unmet::RequestOnTheStatement]
        );
    }

    #[test]
    fn no_outcome_and_stopped_payments_are_unmet_whatever_else_holds() {
        let open = HeldBatch {
            proven: None,
            payments_stopped: true,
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
