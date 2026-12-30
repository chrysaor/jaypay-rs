use time::OffsetDateTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Held,
    Stopped,
    Dropped,
    Filling,
    Made,
    AtTheBank,
    Confirming,
    Confirmed,
    Refused,
    Cancelled,
    NotSent,
    Returned,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Self::Held => "HELD",
            Self::Stopped => "DRAFT_STOPPED",
            Self::Dropped => "DRAFT_DROPPED",
            Self::Filling => "DRAFT_FILLING",
            Self::Made => "MADE",
            Self::AtTheBank => "AT_THE_BANK",
            Self::Confirming => "CONFIRMING",
            Self::Confirmed => "CONFIRMED",
            Self::Refused => "REFUSED",
            Self::Cancelled => "CANCELLED",
            Self::NotSent => "NOT_SENT",
            Self::Returned => "RETURNED",
        }
    }

    pub fn is_stuck(self) -> bool {
        matches!(self, Self::Held | Self::Stopped | Self::Returned)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    Moved,
    Refused,
    Cancelled,
    NotSent,
}

impl Closed {
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "MOVED" => Some(Self::Moved),
            "REFUSED" => Some(Self::Refused),
            "CANCELLED" => Some(Self::Cancelled),
            "NOT_SENT" => Some(Self::NotSent),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Reached {
    pub queued_at: OffsetDateTime,
    pub stopped_at: Option<OffsetDateTime>,
    pub dropped_at: Option<OffsetDateTime>,
    pub made_at: Option<OffsetDateTime>,
    pub granted_at: Option<OffsetDateTime>,
    pub closed: Option<(Closed, OffsetDateTime)>,
    pub confirmed_at: Option<OffsetDateTime>,
    pub returned_at: Option<OffsetDateTime>,
    pub taken_again: bool,
    pub held_at: Option<OffsetDateTime>,
}

impl Reached {
    pub fn is_stuck(&self) -> bool {
        let (stage, _) = self.stage();
        stage.is_stuck() && !(stage == Stage::Returned && self.taken_again)
    }

    pub fn stage(&self) -> (Stage, OffsetDateTime) {
        if let Some(at) = self.held_at {
            return (Stage::Held, at);
        }
        if let Some(at) = self.returned_at {
            return (Stage::Returned, at);
        }
        match self.closed {
            Some((Closed::Refused, at)) => return (Stage::Refused, at),
            Some((Closed::Cancelled, at)) => return (Stage::Cancelled, at),
            Some((Closed::NotSent, at)) => return (Stage::NotSent, at),
            Some((Closed::Moved, moved_at)) => {
                return self
                    .confirmed_at
                    .map_or((Stage::Confirming, moved_at), |at| (Stage::Confirmed, at));
            }
            None => {}
        }
        [
            (Stage::AtTheBank, self.granted_at),
            (Stage::Made, self.made_at),
            (Stage::Stopped, self.stopped_at),
            (Stage::Dropped, self.dropped_at),
        ]
        .into_iter()
        .find_map(|(stage, at)| at.map(|at| (stage, at)))
        .unwrap_or((Stage::Filling, self.queued_at))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatementMatch {
    Matched,
    ChangedAfterTheMatch,
    Ambiguous,
    AmountDiffers,
    SourceIncomplete,
    LineWithoutAnEntry,
    NotYet,
}

impl StatementMatch {
    pub fn of(matched: bool, entry: Option<&str>, line: Option<(&str, Option<&str>)>) -> Self {
        let reviewed = matches!(
            line,
            Some((
                _,
                Some("ALLOCATED_LINE_CHANGED" | "ALLOCATED_LINE_WITHDRAWN")
            ))
        );
        if reviewed {
            return Self::ChangedAfterTheMatch;
        }
        if matched {
            return Self::Matched;
        }
        match entry.or(line.map(|(state, _)| state)) {
            Some("AMBIGUOUS") => Self::Ambiguous,
            Some("AMOUNT_MISMATCH") => Self::AmountDiffers,
            Some("SOURCE_INCOMPLETE") => Self::SourceIncomplete,
            _ if entry.is_none() && line.is_some() => Self::LineWithoutAnEntry,
            _ => Self::NotYet,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Matched => "MATCHED",
            Self::ChangedAfterTheMatch => "CHANGED_AFTER_THE_MATCH",
            Self::Ambiguous => "AMBIGUOUS",
            Self::AmountDiffers => "AMOUNT_MISMATCH",
            Self::SourceIncomplete => "SOURCE_INCOMPLETE",
            Self::LineWithoutAnEntry => "LINE_WITHOUT_AN_ENTRY",
            Self::NotYet => "NOT_YET",
        }
    }
}

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::*;

    fn at(minute: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + Duration::minutes(minute)
    }

    fn filling() -> Reached {
        Reached {
            queued_at: at(0),
            stopped_at: None,
            dropped_at: None,
            made_at: None,
            granted_at: None,
            closed: None,
            confirmed_at: None,
            returned_at: None,
            taken_again: false,
            held_at: None,
        }
    }

    #[test]
    fn a_returned_batch_is_stuck_until_a_later_batch_takes_all_its_payments() {
        let returned = Reached {
            closed: Some((Closed::Moved, at(3))),
            returned_at: Some(at(5)),
            ..filling()
        };
        assert!(returned.is_stuck());
        let taken = Reached {
            taken_again: true,
            ..returned
        };
        assert_eq!(taken.stage(), (Stage::Returned, at(5)));
        assert!(!taken.is_stuck());
        let held = Reached {
            held_at: Some(at(6)),
            ..taken
        };
        assert!(held.is_stuck());
        let stopped = Reached {
            stopped_at: Some(at(1)),
            taken_again: true,
            ..filling()
        };
        assert!(stopped.is_stuck());
        assert!(!filling().is_stuck());
    }

    #[test]
    fn a_batch_is_at_the_last_step_it_reached_since_that_step() {
        let mut batch = filling();
        assert_eq!(batch.stage(), (Stage::Filling, at(0)));
        batch.made_at = Some(at(1));
        assert_eq!(batch.stage(), (Stage::Made, at(1)));
        batch.granted_at = Some(at(2));
        assert_eq!(batch.stage(), (Stage::AtTheBank, at(2)));
        batch.closed = Some((Closed::Moved, at(3)));
        assert_eq!(batch.stage(), (Stage::Confirming, at(3)));
        batch.confirmed_at = Some(at(4));
        assert_eq!(batch.stage(), (Stage::Confirmed, at(4)));
        batch.returned_at = Some(at(5));
        assert_eq!(batch.stage(), (Stage::Returned, at(5)));
        batch.held_at = Some(at(6));
        assert_eq!(batch.stage(), (Stage::Held, at(6)));
    }

    #[test]
    fn a_draft_and_a_batch_the_bank_did_not_pay_say_how_they_ended() {
        let stopped = Reached {
            stopped_at: Some(at(1)),
            ..filling()
        };
        let dropped = Reached {
            dropped_at: Some(at(2)),
            ..filling()
        };
        assert_eq!(stopped.stage(), (Stage::Stopped, at(1)));
        assert_eq!(dropped.stage(), (Stage::Dropped, at(2)));
        for (closed, stage) in [
            (Closed::Refused, Stage::Refused),
            (Closed::Cancelled, Stage::Cancelled),
            (Closed::NotSent, Stage::NotSent),
        ] {
            let ended = Reached {
                made_at: Some(at(1)),
                granted_at: Some(at(2)),
                closed: Some((closed, at(3))),
                ..filling()
            };
            assert_eq!(ended.stage(), (stage, at(3)));
        }
    }

    #[test]
    fn only_a_hold_a_stopped_draft_and_a_return_go_on_by_nothing() {
        let stuck = [
            Stage::Held,
            Stage::Stopped,
            Stage::Dropped,
            Stage::Filling,
            Stage::Made,
            Stage::AtTheBank,
            Stage::Confirming,
            Stage::Confirmed,
            Stage::Refused,
            Stage::Cancelled,
            Stage::Returned,
        ]
        .into_iter()
        .filter(|stage| stage.is_stuck())
        .collect::<Vec<_>>();
        assert_eq!(stuck, [Stage::Held, Stage::Stopped, Stage::Returned]);
    }

    #[test]
    fn a_match_that_the_bank_changed_later_is_no_match_and_a_line_alone_is_named() {
        let changed = Some(("AMBIGUOUS", Some("ALLOCATED_LINE_CHANGED")));
        for (matched, entry, line, expected) in [
            (true, None, None, StatementMatch::Matched),
            (true, None, changed, StatementMatch::ChangedAfterTheMatch),
            (false, None, None, StatementMatch::NotYet),
            (false, Some("UNMATCHED"), None, StatementMatch::NotYet),
            (
                false,
                None,
                Some(("UNMATCHED", None)),
                StatementMatch::LineWithoutAnEntry,
            ),
            (
                false,
                Some("AMOUNT_MISMATCH"),
                Some(("AMOUNT_MISMATCH", None)),
                StatementMatch::AmountDiffers,
            ),
            (
                false,
                Some("AMBIGUOUS"),
                Some(("AMBIGUOUS", Some("ALLOCATION_CONFLICT"))),
                StatementMatch::Ambiguous,
            ),
        ] {
            assert_eq!(
                StatementMatch::of(matched, entry, line),
                expected,
                "{matched} {entry:?} {line:?}"
            );
        }
    }
}
