use super::*;
use crate::domain::{BankSide, ComparisonOutcome, LedgerSide, compare_balances};
use time::{Date, Duration, Month};

fn scope() -> Scope<'static> {
    Scope {
        account: "settlement",
        currency: "KRW",
        day: Date::from_calendar_date(2026, Month::January, 1).unwrap(),
        cut_off: Date::from_calendar_date(2026, Month::January, 1)
            .unwrap()
            .with_hms(15, 0, 0)
            .unwrap()
            .assume_utc(),
        revision: 2,
    }
}

fn closing(balance: i64) -> Closing<'static> {
    Closing {
        scope: scope(),
        balance,
    }
}

fn timing(movement: &'static str, side: Side, amount: i64) -> Item<'static> {
    Item {
        scope: scope(),
        movement,
        amount,
        side,
        first_seen: scope().day,
        evidence: Evidence::Timing(movement),
    }
}

fn compare(ledger: i64, bank: i64, open: &[Item<'_>]) -> Outcome {
    bridge(Some(closing(ledger)), Some(closing(bank)), Some(open))
}

#[test]
fn a_gap_within_the_old_range_is_not_a_set_of_movements() {
    let ledger = LedgerSide {
        payouts: 600,
        payouts_not_confirmed: 600,
        ..Default::default()
    };
    let bank = BankSide {
        closing_balance: 450,
        moved_payouts: 450,
        ..Default::default()
    };
    assert_eq!(
        compare_balances(&bank, &ledger).outcome,
        ComparisonOutcome::Explained
    );
    let open = [
        timing("a", Side::Ledger, 100),
        timing("b", Side::Ledger, 200),
        timing("c", Side::Ledger, 300),
    ];
    assert_eq!(
        compare(ledger.balance(), bank.closing_balance, &open),
        Outcome::Difference
    );
}

#[test]
fn both_signed_sides_count_even_after_escalation_and_on_replay() {
    let mut open = [
        timing("a", Side::Ledger, -100),
        timing("b", Side::Bank, -20),
        timing("c", Side::Bank, 50),
    ];
    for (item, age) in open.iter_mut().zip([1, 2, 30]) {
        item.first_seen -= Duration::days(age);
    }
    let expected = Outcome::Balanced {
        ledger_only: -100,
        bank_only: 30,
        overdue: 2,
    };
    assert_eq!(compare(500, 630, &open), expected);
    open.reverse();
    assert_eq!(compare(500, 630, &open), expected);
    assert_eq!(compare(500, 631, &open), Outcome::Difference);
}

#[test]
fn equal_net_exceptions_stay_open() {
    for evidence in [
        Evidence::Unmatched,
        Evidence::Ambiguous,
        Evidence::AmountMismatch,
    ] {
        let mut open = [timing("a", Side::Bank, 20), timing("b", Side::Ledger, 20)];
        for item in &mut open {
            item.evidence = evidence;
        }
        assert_eq!(compare(700, 700, &open), Outcome::Difference);
    }
}

#[test]
fn missing_evidence_is_distinct_from_a_complete_empty_set() {
    let zero = Some(closing(0));
    assert_eq!(bridge(None, zero, Some(&[])), Outcome::Incomplete);
    assert_eq!(bridge(zero, None, Some(&[])), Outcome::Incomplete);
    assert_eq!(bridge(zero, zero, None), Outcome::Incomplete);
    assert_eq!(
        compare(0, 0, &[]),
        Outcome::Balanced {
            ledger_only: 0,
            bank_only: 0,
            overdue: 0
        }
    );
}

#[test]
fn an_identity_cannot_explain_two_items_even_on_opposite_sides() {
    let first = timing("a", Side::Bank, 50);
    assert_eq!(compare(0, 100, &[first, first]), Outcome::Incomplete);
    let mut other = timing("a", Side::Ledger, 70);
    other.evidence = Evidence::Timing("other-allocation");
    assert_eq!(compare(20, 0, &[first, other]), Outcome::Incomplete);
}

#[test]
fn each_closing_and_item_belongs_to_the_same_statement() {
    for change in [
        |s: &mut Scope<'_>| s.account = "other",
        |s: &mut Scope<'_>| s.currency = "USD",
        |s: &mut Scope<'_>| s.day -= Duration::DAY,
        |s: &mut Scope<'_>| s.cut_off -= Duration::SECOND,
        |s: &mut Scope<'_>| s.revision = 1,
    ] {
        let mut bank = closing(0);
        change(&mut bank.scope);
        assert_eq!(
            bridge(Some(closing(0)), Some(bank), Some(&[])),
            Outcome::Incomplete
        );
        let mut item = timing("a", Side::Bank, 100);
        change(&mut item.scope);
        assert_eq!(compare(0, 100, &[item]), Outcome::Incomplete);
    }
}

#[test]
fn even_equal_scopes_require_an_account_krw_and_a_positive_revision() {
    for change in [
        |s: &mut Scope<'_>| s.account = " ",
        |s: &mut Scope<'_>| s.currency = "USD",
        |s: &mut Scope<'_>| s.revision = 0,
    ] {
        let mut end = closing(0);
        change(&mut end.scope);
        assert_eq!(bridge(Some(end), Some(end), Some(&[])), Outcome::Incomplete);
    }
}

#[test]
fn a_timing_difference_requires_an_identity_evidence_and_a_known_date() {
    for change in [
        |item: &mut Item<'_>| item.movement = " ",
        |item: &mut Item<'_>| item.evidence = Evidence::Timing(" "),
        |item: &mut Item<'_>| item.first_seen += Duration::DAY,
    ] {
        let mut item = timing("a", Side::Ledger, 20);
        change(&mut item);
        assert_eq!(compare(20, 0, &[item]), Outcome::Incomplete);
    }
}

#[test]
fn sums_wider_than_a_balance_do_not_wrap() {
    let open = [
        timing("a", Side::Bank, i64::MAX),
        timing("b", Side::Bank, 1),
    ];
    assert_eq!(
        compare(i64::MIN, 0, &open),
        Outcome::Balanced {
            ledger_only: 0,
            bank_only: i128::from(i64::MAX) + 1,
            overdue: 0
        }
    );
    assert_eq!(compare(0, i64::MIN, &open), Outcome::Difference);
}

#[test]
fn two_different_movements_cannot_reuse_one_timing_allocation() {
    let first = timing("a", Side::Bank, 80);
    let mut other = timing("b", Side::Ledger, 80);
    other.evidence = first.evidence;
    assert_eq!(compare(0, 0, &[first, other]), Outcome::Incomplete);
}

#[test]
fn an_exception_cannot_hide_malformed_evidence_in_either_order() {
    let mut unmatched = timing("a", Side::Ledger, 100);
    unmatched.evidence = Evidence::Unmatched;
    let invalid = timing("b", Side::Bank, 0);
    for items in [[unmatched, invalid], [invalid, unmatched]] {
        assert_eq!(compare(0, 0, &items), Outcome::Incomplete);
    }
}

#[test]
fn equal_cutoffs_must_still_end_the_statement_day() {
    for drift in [-Duration::NANOSECOND, Duration::NANOSECOND, Duration::DAY] {
        let mut end = closing(0);
        end.scope.cut_off += drift;
        assert_eq!(bridge(Some(end), Some(end), Some(&[])), Outcome::Incomplete);
    }
}

#[test]
fn the_last_representable_day_has_no_following_seoul_midnight() {
    let mut end = closing(0);
    end.scope.day = Date::MAX;
    end.scope.cut_off = Date::MAX.with_hms(15, 0, 0).unwrap().assume_utc();
    assert_eq!(bridge(Some(end), Some(end), Some(&[])), Outcome::Incomplete);
}

#[test]
fn the_same_midnight_in_seoul_and_utc_closes_leap_day_and_year_end() {
    let seoul = time::UtcOffset::from_hms(9, 0, 0).unwrap();
    for day in [
        Date::from_calendar_date(2024, Month::February, 29).unwrap(),
        Date::from_calendar_date(2025, Month::December, 31).unwrap(),
    ] {
        let mut ledger = closing(0);
        ledger.scope.day = day;
        ledger.scope.cut_off = day.with_hms(15, 0, 0).unwrap().assume_utc();
        let mut bank = ledger;
        bank.scope.cut_off = day.next_day().unwrap().midnight().assume_offset(seoul);
        assert_eq!(
            bridge(Some(ledger), Some(bank), Some(&[])),
            Outcome::Balanced {
                ledger_only: 0,
                bank_only: 0,
                overdue: 0,
            }
        );
    }
}
