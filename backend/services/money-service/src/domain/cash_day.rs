use time::{Date, OffsetDateTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sides {
    pub ledger_balance: i64,
    pub ledger_at_start: i64,
    pub bank_close: i64,
    pub bank_at_start: i64,
    pub ledger_only: i64,
    pub bank_only: i64,
}

impl Sides {
    pub fn gap(&self) -> Option<i64> {
        let wide = (i128::from(self.ledger_balance) - i128::from(self.ledger_at_start))
            - i128::from(self.ledger_only)
            + i128::from(self.bank_only)
            - (i128::from(self.bank_close) - i128::from(self.bank_at_start));
        i64::try_from(wide).ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DayResult {
    Balanced,
    Difference,
}

impl DayResult {
    pub fn of(gap: i64, exceptions: i64) -> Self {
        if gap == 0 && exceptions == 0 {
            Self::Balanced
        } else {
            Self::Difference
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Balanced => "BALANCED",
            Self::Difference => "DIFFERENCE",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Boundary {
    pub statement_revision: Option<i32>,
    pub cut_off: OffsetDateTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Aggregate<'a> {
    pub outcome: &'a str,
    pub boundary: Boundary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agreement {
    Same,
    Stricter,
    Missed,
    NotComparable,
}

impl Agreement {
    pub fn of(
        result: DayResult,
        judged_on: Boundary,
        first_basis_of_the_day: bool,
        aggregate: Option<Aggregate<'_>>,
    ) -> Self {
        let Some(aggregate) = aggregate else {
            return Self::NotComparable;
        };
        if !first_basis_of_the_day
            || judged_on.statement_revision.is_none()
            || aggregate.boundary != judged_on
        {
            return Self::NotComparable;
        }
        let found_none = match aggregate.outcome {
            "AGREES" | "EXPLAINED" => true,
            "DIFFERENCE_FOUND" => false,
            _ => return Self::NotComparable,
        };
        match (result, found_none) {
            (DayResult::Balanced, true) | (DayResult::Difference, false) => Self::Same,
            (DayResult::Difference, true) => Self::Stricter,
            (DayResult::Balanced, false) => Self::Missed,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Same => "SAME",
            Self::Stricter => "STRICTER",
            Self::Missed => "MISSED",
            Self::NotComparable => "NOT_COMPARABLE",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waits {
    NoStart,
    BeforeTheStart,
    StartNotTheLedger,
    PassStopped,
    LedgerWentBack,
    StatementNotPinned,
    LinesNotTaken,
    LedgerNotAccepted,
    NotJudgedYet,
}

impl Waits {
    pub fn name(self) -> &'static str {
        match self {
            Self::NoStart => "NO_START",
            Self::BeforeTheStart => "BEFORE_THE_START",
            Self::StartNotTheLedger => "START_NOT_THE_LEDGER",
            Self::PassStopped => "PASS_STOPPED",
            Self::LedgerWentBack => "LEDGER_WENT_BACK",
            Self::StatementNotPinned => "STATEMENT_NOT_PINNED",
            Self::LinesNotTaken => "LINES_NOT_TAKEN",
            Self::LedgerNotAccepted => "LEDGER_NOT_ACCEPTED",
            Self::NotJudgedYet => "NOT_JUDGED_YET",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Known {
    pub start: Option<Date>,
    pub start_is_the_ledger: bool,
    pub ledger_went_back: bool,
    pub stopped_from: Option<Date>,
    pub first_day_not_taken: Option<(Date, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OfADay {
    pub day: Date,
    pub accepted: bool,
    pub judged_as_it_is: bool,
}

pub fn waits(known: &Known, of: &OfADay) -> Option<(Waits, Option<Date>)> {
    let Some(start) = known.start else {
        return Some((Waits::NoStart, None));
    };
    if of.day <= start {
        return Some((Waits::BeforeTheStart, Some(start)));
    }
    if !known.start_is_the_ledger {
        return Some((Waits::StartNotTheLedger, Some(start)));
    }
    if known.ledger_went_back {
        return Some((Waits::LedgerWentBack, None));
    }
    if let Some(from) = known.stopped_from.filter(|from| *from <= of.day) {
        return Some((Waits::PassStopped, Some(from)));
    }
    if let Some((first, pinned)) = known.first_day_not_taken.filter(|(day, _)| *day <= of.day) {
        let why = if pinned {
            Waits::LinesNotTaken
        } else {
            Waits::StatementNotPinned
        };
        return Some((why, Some(first)));
    }
    if !of.accepted {
        return Some((Waits::LedgerNotAccepted, Some(of.day)));
    }
    (!of.judged_as_it_is).then_some((Waits::NotJudgedYet, Some(of.day)))
}

pub fn last_day_a_statement_can_be_missing_of(asked_to: Date, last_pinned: Date) -> Date {
    asked_to.min(last_pinned.next_day().unwrap_or(last_pinned))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Matched {
    pub amount: i64,
    pub day: Date,
}

pub fn a_review_adds(listed_now: Option<Matched>, matched: Matched, on: Date) -> i128 {
    let counted = |line: Matched| {
        if line.day <= on {
            i128::from(line.amount)
        } else {
            0
        }
    };
    listed_now.map_or(0, counted) - counted(matched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, datetime};

    #[test]
    fn no_day_after_the_one_behind_the_last_pin_is_looked_at_for_a_missing_statement() {
        let last_pinned = date!(2026 - 01 - 11);
        for (asked_to, looked_to) in [
            (date!(2026 - 01 - 10), date!(2026 - 01 - 10)),
            (date!(2026 - 01 - 12), date!(2026 - 01 - 12)),
            (date!(9999 - 12 - 31), date!(2026 - 01 - 12)),
        ] {
            assert_eq!(
                last_day_a_statement_can_be_missing_of(asked_to, last_pinned),
                looked_to
            );
        }
        assert_eq!(
            last_day_a_statement_can_be_missing_of(Date::MAX, Date::MAX),
            Date::MAX
        );
    }

    const EVEN: Sides = Sides {
        ledger_balance: 1_700,
        ledger_at_start: 1_000,
        bank_close: 1_400,
        bank_at_start: 1_000,
        ledger_only: 500,
        bank_only: 200,
    };

    #[test]
    fn the_gap_is_what_the_open_items_leave_of_the_two_movements() {
        assert_eq!(EVEN.gap(), Some(0));
    }

    #[test]
    fn each_amount_alone_moves_the_gap() {
        let moved = [
            Sides {
                ledger_balance: 1_701,
                ..EVEN
            },
            Sides {
                ledger_at_start: 999,
                ..EVEN
            },
            Sides {
                bank_close: 1_399,
                ..EVEN
            },
            Sides {
                bank_at_start: 1_001,
                ..EVEN
            },
            Sides {
                ledger_only: 499,
                ..EVEN
            },
            Sides {
                bank_only: 201,
                ..EVEN
            },
        ];
        for sides in moved {
            assert_eq!(sides.gap(), Some(1), "{sides:?}");
        }
    }

    #[test]
    fn a_gap_too_wide_to_keep_is_no_gap() {
        let wide = Sides {
            ledger_balance: i64::MAX,
            ledger_at_start: i64::MIN,
            ..EVEN
        };
        assert_eq!(wide.gap(), None);
    }

    #[test]
    fn a_day_is_balanced_only_with_no_gap_and_no_exception() {
        assert_eq!(DayResult::of(0, 0), DayResult::Balanced);
        assert_eq!(DayResult::of(1, 0), DayResult::Difference);
        assert_eq!(DayResult::of(-1, 0), DayResult::Difference);
        assert_eq!(DayResult::of(0, 1), DayResult::Difference);
    }

    const JUDGED_ON: Boundary = Boundary {
        statement_revision: Some(41),
        cut_off: datetime!(2026-01-11 15:00 UTC),
    };

    fn compared(outcome: &str) -> Option<Aggregate<'_>> {
        Some(Aggregate {
            outcome,
            boundary: JUDGED_ON,
        })
    }

    #[test]
    fn the_two_checks_agree_or_one_is_stricter_or_one_missed() {
        use Agreement::*;
        use DayResult::*;
        for (result, outcome, agreement) in [
            (Balanced, "AGREES", Same),
            (Balanced, "EXPLAINED", Same),
            (Difference, "DIFFERENCE_FOUND", Same),
            (Balanced, "DIFFERENCE_FOUND", Missed),
            (Difference, "AGREES", Stricter),
            (Difference, "EXPLAINED", Stricter),
            (Balanced, "STATEMENT_NOT_READ", NotComparable),
            (Difference, "LEDGER_NOT_VERIFIED", NotComparable),
        ] {
            assert_eq!(
                Agreement::of(result, JUDGED_ON, true, compared(outcome)),
                agreement,
                "{result:?} {outcome}"
            );
        }
    }

    #[test]
    fn two_checks_of_other_inputs_are_not_compared() {
        let same = compared("AGREES").unwrap();
        let other_revision = Aggregate {
            boundary: Boundary {
                statement_revision: Some(42),
                ..JUDGED_ON
            },
            ..same
        };
        let no_revision = Aggregate {
            boundary: Boundary {
                statement_revision: None,
                ..JUDGED_ON
            },
            ..same
        };
        let other_cut_off = Aggregate {
            boundary: Boundary {
                cut_off: datetime!(2026-01-11 15:00:01 UTC),
                ..JUDGED_ON
            },
            ..same
        };
        let balanced = DayResult::Balanced;
        assert_eq!(
            Agreement::of(balanced, JUDGED_ON, true, Some(same)),
            Agreement::Same
        );
        for other in [
            None,
            Some(other_revision),
            Some(no_revision),
            Some(other_cut_off),
        ] {
            assert_eq!(
                Agreement::of(balanced, JUDGED_ON, true, other),
                Agreement::NotComparable,
                "{other:?}"
            );
        }
        assert_eq!(
            Agreement::of(balanced, JUDGED_ON, false, Some(same)),
            Agreement::NotComparable
        );
        let pin_without_the_kept_revision = Boundary {
            statement_revision: None,
            ..JUDGED_ON
        };
        assert_eq!(
            Agreement::of(
                balanced,
                pin_without_the_kept_revision,
                true,
                Some(no_revision)
            ),
            Agreement::NotComparable
        );
    }

    const START: Date = date!(2026 - 01 - 10);
    const KNOWN: Known = Known {
        start: Some(START),
        start_is_the_ledger: true,
        ledger_went_back: false,
        stopped_from: None,
        first_day_not_taken: None,
    };
    const JUDGED: OfADay = OfADay {
        day: date!(2026 - 01 - 12),
        accepted: true,
        judged_as_it_is: true,
    };

    #[test]
    fn a_day_with_everything_known_waits_for_nothing() {
        assert_eq!(waits(&KNOWN, &JUDGED), None);
    }

    #[test]
    fn each_thing_not_known_alone_makes_a_day_wait() {
        let day = Some(JUDGED.day);
        let cases = [
            (
                Known {
                    start: None,
                    ..KNOWN
                },
                JUDGED,
                Waits::NoStart,
                None,
            ),
            (
                KNOWN,
                OfADay {
                    day: START,
                    ..JUDGED
                },
                Waits::BeforeTheStart,
                Some(START),
            ),
            (
                Known {
                    start_is_the_ledger: false,
                    ..KNOWN
                },
                JUDGED,
                Waits::StartNotTheLedger,
                Some(START),
            ),
            (
                Known {
                    stopped_from: day,
                    ..KNOWN
                },
                JUDGED,
                Waits::PassStopped,
                day,
            ),
            (
                Known {
                    first_day_not_taken: Some((date!(2026 - 01 - 11), false)),
                    ..KNOWN
                },
                JUDGED,
                Waits::StatementNotPinned,
                Some(date!(2026 - 01 - 11)),
            ),
            (
                Known {
                    first_day_not_taken: Some((date!(2026 - 01 - 12), true)),
                    ..KNOWN
                },
                JUDGED,
                Waits::LinesNotTaken,
                day,
            ),
            (
                KNOWN,
                OfADay {
                    accepted: false,
                    ..JUDGED
                },
                Waits::LedgerNotAccepted,
                day,
            ),
            (
                Known {
                    ledger_went_back: true,
                    ..KNOWN
                },
                JUDGED,
                Waits::LedgerWentBack,
                None,
            ),
            (
                KNOWN,
                OfADay {
                    judged_as_it_is: false,
                    ..JUDGED
                },
                Waits::NotJudgedYet,
                day,
            ),
        ];
        for (known, of, why, on) in cases {
            assert_eq!(waits(&known, &of), Some((why, on)), "{why:?}");
        }
    }

    #[test]
    fn a_day_before_the_one_that_stopped_the_pass_does_not_wait() {
        let later = Known {
            stopped_from: Some(date!(2026 - 01 - 13)),
            first_day_not_taken: Some((date!(2026 - 01 - 13), false)),
            ..KNOWN
        };
        assert_eq!(waits(&later, &JUDGED), None);
    }

    #[test]
    fn a_review_adds_what_the_bank_lists_now_less_what_was_matched() {
        let on = date!(2026 - 01 - 12);
        let matched = Matched {
            amount: 100,
            day: date!(2026 - 01 - 11),
        };
        let now = |amount, day| Some(Matched { amount, day });
        assert_eq!(
            a_review_adds(now(90, date!(2026 - 01 - 11)), matched, on),
            -10
        );
        assert_eq!(a_review_adds(None, matched, on), -100);
        assert_eq!(
            a_review_adds(now(100, date!(2026 - 01 - 13)), matched, on),
            -100
        );
        assert_eq!(
            a_review_adds(
                now(100, date!(2026 - 01 - 12)),
                matched,
                date!(2026 - 01 - 10)
            ),
            0
        );
        let matched_later = Matched {
            amount: 100,
            day: date!(2026 - 01 - 13),
        };
        assert_eq!(
            a_review_adds(now(90, date!(2026 - 01 - 12)), matched_later, on),
            90
        );
    }
}
