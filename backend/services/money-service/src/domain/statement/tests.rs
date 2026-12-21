use super::*;
use time::{Duration, Month};

fn day() -> Date {
    Date::from_calendar_date(2026, Month::January, 1).unwrap()
}

fn opening() -> OffsetDateTime {
    day().midnight().assume_utc() - Duration::hours(9)
}

fn identity() -> StatementId {
    StatementId {
        account: "settlement".into(),
        currency: "KRW".into(),
        day: day(),
        revision: 2,
    }
}

fn line(transaction_number: i64, amount: i64) -> Line {
    Line {
        source: identity(),
        transaction_number,
        request_id: "same-request".into(),
        amount,
        booked_at: opening(),
    }
}

fn evidence() -> (Controls, PriorClose, Statement) {
    (
        Controls {
            id: identity(),
            count: 2,
            credits: 300,
            debits: 200,
        },
        PriorClose {
            account: "settlement".into(),
            currency: "KRW".into(),
            day: day().previous_day().unwrap(),
            balance: 500,
        },
        Statement {
            id: identity(),
            opening: 500,
            closing: 600,
            lines: vec![line(1, 300), line(2, -200)],
        },
    )
}

#[test]
fn a_replay_in_another_order_keeps_both_transactions_of_one_request() {
    let (controls, prior, mut statement) = evidence();
    assert!(complete(&controls, Some(&prior), Some(&statement)));
    statement.lines.reverse();
    assert!(complete(&controls, Some(&prior), Some(&statement)));
    statement.lines[1].transaction_number = 2;
    assert!(!complete(&controls, Some(&prior), Some(&statement)));
}

#[test]
fn only_an_issued_empty_statement_with_a_prior_close_proves_no_activity() {
    let (mut controls, prior, mut statement) = evidence();
    controls.count = 0;
    controls.credits = 0;
    controls.debits = 0;
    statement.closing = statement.opening;
    statement.lines.clear();
    assert!(!complete(&controls, Some(&prior), None));
    assert!(!complete(&controls, None, Some(&statement)));
    assert!(complete(&controls, Some(&prior), Some(&statement)));
}

#[test]
fn the_account_currency_day_and_revision_must_match_the_expected_statement() {
    for change in [
        |id: &mut StatementId| id.account.push('2'),
        |id: &mut StatementId| id.currency = "USD".into(),
        |id: &mut StatementId| id.day = id.day.next_day().unwrap(),
        |id: &mut StatementId| id.revision = 1,
    ] {
        let (mut controls, prior, statement) = evidence();
        change(&mut controls.id);
        assert!(!complete(&controls, Some(&prior), Some(&statement)));
    }
}

#[test]
fn agreeing_on_an_invalid_identity_does_not_make_it_valid() {
    let (mut controls, mut prior, mut statement) = evidence();
    controls.id.currency = "USD".into();
    prior.currency = "USD".into();
    statement.id.currency = "USD".into();
    for line in &mut statement.lines {
        line.source.currency = "USD".into();
    }
    assert!(!complete(&controls, Some(&prior), Some(&statement)));

    let (mut controls, mut prior, mut statement) = evidence();
    controls.id.account = " ".into();
    prior.account = " ".into();
    statement.id.account = " ".into();
    for line in &mut statement.lines {
        line.source.account = " ".into();
    }
    assert!(!complete(&controls, Some(&prior), Some(&statement)));

    let (mut controls, prior, mut statement) = evidence();
    controls.id.revision = 0;
    statement.id.revision = 0;
    for line in &mut statement.lines {
        line.source.revision = 0;
    }
    assert!(!complete(&controls, Some(&prior), Some(&statement)));
}

#[test]
fn the_previous_day_must_close_at_the_opening_balance_of_the_same_account_and_currency() {
    for change in [
        |p: &mut PriorClose| p.day = p.day.previous_day().unwrap(),
        |p: &mut PriorClose| p.balance += 1,
        |p: &mut PriorClose| p.account.push('2'),
        |p: &mut PriorClose| p.currency = "USD".into(),
    ] {
        let (controls, mut prior, statement) = evidence();
        change(&mut prior);
        assert!(!complete(&controls, Some(&prior), Some(&statement)));
    }
}

#[test]
fn equal_net_movements_cannot_hide_a_missing_pair_or_changed_gross_totals() {
    let (mut controls, prior, mut statement) = evidence();
    controls.count = 4;
    controls.credits += 50;
    controls.debits += 50;
    assert!(!complete(&controls, Some(&prior), Some(&statement)));
    controls.count = 2;
    assert!(!complete(&controls, Some(&prior), Some(&statement)));
    statement.lines = vec![line(1, 350), line(2, -250)];
    assert!(complete(&controls, Some(&prior), Some(&statement)));
    controls.count = 3;
    assert!(!complete(&controls, Some(&prior), Some(&statement)));
    statement.lines.push(line(3, 0));
    assert!(!complete(&controls, Some(&prior), Some(&statement)));
}

#[test]
fn each_line_needs_a_bank_number_and_a_request() {
    let (controls, prior, mut statement) = evidence();
    statement.lines[0].transaction_number = 0;
    assert!(!complete(&controls, Some(&prior), Some(&statement)));
    statement.lines[0].transaction_number = 1;
    statement.lines[0].request_id = " ".into();
    assert!(!complete(&controls, Some(&prior), Some(&statement)));
}

#[test]
fn the_seoul_day_includes_only_its_first_midnight() {
    let (controls, prior, mut statement) = evidence();
    let next = opening() + Duration::DAY;
    for (instant, accepted) in [
        (opening() - Duration::NANOSECOND, false),
        (opening(), true),
        (next - Duration::NANOSECOND, true),
        (next, false),
    ] {
        statement.lines[0].booked_at = instant;
        assert_eq!(
            complete(&controls, Some(&prior), Some(&statement)),
            accepted
        );
    }
}

#[test]
fn the_closing_balance_must_agree_without_wrapping_the_sum_or_the_debit() {
    let (mut controls, prior, mut statement) = evidence();
    statement.closing += 1;
    assert!(!complete(&controls, Some(&prior), Some(&statement)));
    controls.count = 1;
    controls.credits = i128::from(i64::MAX);
    controls.debits = 0;
    statement.lines = vec![line(1, i64::MAX)];
    statement.closing = i64::MIN + 499;
    assert!(!complete(&controls, Some(&prior), Some(&statement)));
    controls.credits = 0;
    controls.debits = -i128::from(i64::MIN);
    statement.lines = vec![line(1, i64::MIN)];
    statement.closing = i64::MIN + 500;
    assert!(complete(&controls, Some(&prior), Some(&statement)));
}

#[test]
fn a_line_from_another_statement_cannot_replace_one_of_the_same_amount() {
    for change in [
        |id: &mut StatementId| id.account.push('2'),
        |id: &mut StatementId| id.currency = "USD".into(),
        |id: &mut StatementId| id.day = id.day.previous_day().unwrap(),
        |id: &mut StatementId| id.revision = 1,
    ] {
        let (controls, prior, mut statement) = evidence();
        let line = &mut statement.lines[0];
        line.transaction_number = 99;
        change(&mut line.source);
        assert!(!complete(&controls, Some(&prior), Some(&statement)));
    }
}
