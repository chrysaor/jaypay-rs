use super::*;
use time::{Duration, Month};

fn tokyo() -> BusinessZone {
    BusinessZone::named("Asia/Tokyo").unwrap()
}

fn adds_up(controls: &Controls, statement: &Statement) -> bool {
    super::adds_up(controls, statement, &tokyo())
}

fn verify_alone<'a>(
    source: &str,
    issue: &ExpectedIssue,
    issued: &'a Issued,
) -> Option<Verified<'a>> {
    super::verify_alone(source, issue, issued, &tokyo())
}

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

fn evidence() -> (Controls, Statement) {
    (
        Controls {
            id: identity(),
            count: 2,
            credits: 300,
            debits: 200,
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
    let (controls, mut statement) = evidence();
    assert!(adds_up(&controls, &statement));
    statement.lines.reverse();
    assert!(adds_up(&controls, &statement));
    statement.lines[1].transaction_number = 2;
    assert!(!adds_up(&controls, &statement));
}

#[test]
fn an_issued_empty_statement_adds_up_only_when_it_closes_as_it_opens() {
    let (mut controls, mut statement) = evidence();
    controls.count = 0;
    controls.credits = 0;
    controls.debits = 0;
    statement.closing = statement.opening;
    statement.lines.clear();
    assert!(adds_up(&controls, &statement));
    statement.closing += 1;
    assert!(!adds_up(&controls, &statement));
}

#[test]
fn the_account_currency_day_and_revision_must_match_the_expected_statement() {
    for change in [
        |id: &mut StatementId| id.account.push('2'),
        |id: &mut StatementId| id.currency = "USD".into(),
        |id: &mut StatementId| id.day = id.day.next_day().unwrap(),
        |id: &mut StatementId| id.revision = 1,
    ] {
        let (mut controls, statement) = evidence();
        change(&mut controls.id);
        assert!(!adds_up(&controls, &statement));
    }
}

#[test]
fn agreeing_on_an_invalid_identity_does_not_make_it_valid() {
    let (mut controls, mut statement) = evidence();
    controls.id.currency = "USD".into();
    statement.id.currency = "USD".into();
    for line in &mut statement.lines {
        line.source.currency = "USD".into();
    }
    assert!(!adds_up(&controls, &statement));

    let (mut controls, mut statement) = evidence();
    controls.id.account = " ".into();
    statement.id.account = " ".into();
    for line in &mut statement.lines {
        line.source.account = " ".into();
    }
    assert!(!adds_up(&controls, &statement));

    let (mut controls, mut statement) = evidence();
    controls.id.revision = 0;
    statement.id.revision = 0;
    for line in &mut statement.lines {
        line.source.revision = 0;
    }
    assert!(!adds_up(&controls, &statement));
}

#[test]
fn equal_net_movements_cannot_hide_a_missing_pair_or_changed_gross_totals() {
    let (mut controls, mut statement) = evidence();
    controls.count = 4;
    controls.credits += 50;
    controls.debits += 50;
    assert!(!adds_up(&controls, &statement));
    controls.count = 2;
    assert!(!adds_up(&controls, &statement));
    statement.lines = vec![line(1, 350), line(2, -250)];
    assert!(adds_up(&controls, &statement));
    controls.count = 3;
    assert!(!adds_up(&controls, &statement));
    statement.lines.push(line(3, 0));
    assert!(!adds_up(&controls, &statement));
}

#[test]
fn each_line_needs_a_bank_number_and_a_request() {
    let (controls, mut statement) = evidence();
    statement.lines[0].transaction_number = 0;
    assert!(!adds_up(&controls, &statement));
    statement.lines[0].transaction_number = 1;
    statement.lines[0].request_id = " ".into();
    assert!(!adds_up(&controls, &statement));
}

#[test]
fn the_day_of_the_zone_includes_only_its_first_midnight() {
    for (name, hours_after_utc) in [("Asia/Tokyo", 9), ("UTC", 0), ("America/New_York", -5)] {
        let zone = BusinessZone::named(name).unwrap();
        let (controls, mut statement) = evidence();
        let first = day().midnight().assume_utc() - Duration::hours(hours_after_utc);
        let next = first + Duration::DAY;
        for (instant, accepted) in [
            (first - Duration::NANOSECOND, false),
            (first, true),
            (next - Duration::NANOSECOND, true),
            (next, false),
        ] {
            for line in &mut statement.lines {
                line.booked_at = instant;
            }
            assert_eq!(
                super::adds_up(&controls, &statement, &zone),
                accepted,
                "{name} {instant}"
            );
        }
    }
}

#[test]
fn the_closing_balance_must_agree_without_wrapping_the_sum_or_the_debit() {
    let (mut controls, mut statement) = evidence();
    statement.closing += 1;
    assert!(!adds_up(&controls, &statement));
    controls.count = 1;
    controls.credits = i128::from(i64::MAX);
    controls.debits = 0;
    statement.lines = vec![line(1, i64::MAX)];
    statement.closing = i64::MIN + 499;
    assert!(!adds_up(&controls, &statement));
    controls.credits = 0;
    controls.debits = -i128::from(i64::MIN);
    statement.lines = vec![line(1, i64::MIN)];
    statement.closing = i64::MIN + 500;
    assert!(adds_up(&controls, &statement));
}

#[test]
fn a_line_from_another_statement_cannot_replace_one_of_the_same_amount() {
    for change in [
        |id: &mut StatementId| id.account.push('2'),
        |id: &mut StatementId| id.currency = "USD".into(),
        |id: &mut StatementId| id.day = id.day.previous_day().unwrap(),
        |id: &mut StatementId| id.revision = 1,
    ] {
        let (controls, mut statement) = evidence();
        let line = &mut statement.lines[0];
        line.transaction_number = 99;
        change(&mut line.source);
        assert!(!adds_up(&controls, &statement));
    }
}

const SOURCE: &str = "test-bank";

fn issue(offset: i64) -> Issued {
    let (mut controls, mut statement) = evidence();
    statement.id.day += Duration::days(offset);
    statement.opening += offset * 100;
    statement.closing += offset * 100;
    controls.id = statement.id.clone();
    for line in &mut statement.lines {
        line.transaction_number += 2 * offset;
        line.booked_at += Duration::days(offset);
        line.source = statement.id.clone();
    }
    Issued {
        source: SOURCE.into(),
        document: format!("day-{offset}"),
        controls,
        statement,
    }
}

fn expected(issue: &Issued) -> ExpectedIssue {
    ExpectedIssue {
        id: issue.statement.id.clone(),
        document: issue.document.clone(),
        digest: issue.digest(),
    }
}

#[test]
fn a_replay_of_another_revision_that_adds_up_cannot_replace_the_expected_issue() {
    let current = issue(0);
    let pinned = expected(&current);
    for revision in [1, 3] {
        let mut other = current.clone();
        other.controls.id.revision = revision;
        other.statement.id.revision = revision;
        for line in &mut other.statement.lines {
            line.source.revision = revision;
        }
        assert!(adds_up(&other.controls, &other.statement));
        assert!(verify_alone(SOURCE, &pinned, &other).is_none());
    }
}

#[test]
fn substituting_a_request_preserves_the_totals_but_invalidates_the_source() {
    let mut received = issue(0);
    let pinned = expected(&received);
    received.statement.lines[0].request_id = "substitute".into();
    assert!(adds_up(&received.controls, &received.statement));
    assert!(verify_alone(SOURCE, &pinned, &received).is_none());
}

#[test]
fn a_reordered_replay_is_harmless_but_a_changed_line_is_not_the_issue() {
    let first = issue(0);
    let pinned = expected(&first);
    let mut replay = first.clone();
    replay.statement.lines.reverse();
    assert_eq!(first.digest(), replay.digest());
    assert!(verify_alone(SOURCE, &pinned, &replay).is_some());
    replay.statement.lines[0].booked_at += Duration::NANOSECOND;
    assert!(verify_alone(SOURCE, &pinned, &replay).is_none());
}

#[test]
fn a_statement_is_verified_only_from_the_requested_source_and_as_the_expected_issue() {
    let received = issue(0);
    let pinned = expected(&received);
    assert!(verify_alone(SOURCE, &pinned, &received).is_some());
    assert!(verify_alone("other", &pinned, &received).is_none());
    assert!(verify_alone(" ", &pinned, &received).is_none());
    for change in [
        |issue: &mut ExpectedIssue| issue.id.revision += 1,
        |issue: &mut ExpectedIssue| issue.id.account = "other".into(),
        |issue: &mut ExpectedIssue| issue.id.currency = "USD".into(),
        |issue: &mut ExpectedIssue| issue.id.day += Duration::DAY,
        |issue: &mut ExpectedIssue| issue.document.push('x'),
        |issue: &mut ExpectedIssue| issue.digest[0] ^= 1,
    ] {
        let mut other = pinned.clone();
        change(&mut other);
        assert!(verify_alone(SOURCE, &other, &received).is_none());
    }
}

#[test]
fn even_the_expected_digest_cannot_excuse_a_statement_that_does_not_add_up() {
    for change in [
        |i: &mut Issued| i.source = "other".into(),
        |i: &mut Issued| i.document = " ".into(),
        |i: &mut Issued| i.controls.credits += 1,
        |i: &mut Issued| i.statement.lines[0].transaction_number = 4,
        |i: &mut Issued| i.statement.closing += 1,
    ] {
        let mut received = issue(1);
        change(&mut received);
        let pinned = expected(&received);
        assert!(verify_alone(SOURCE, &pinned, &received).is_none());
    }
}

#[test]
fn the_statement_digest_agrees_with_the_independent_v1_fixture() {
    let (controls, statement) = evidence();
    let issued = Issued {
        source: "bank-a".into(),
        document: "doc-2".into(),
        controls,
        statement,
    };
    assert_eq!(
        issued.digest(),
        [
            0xa1, 0x43, 0x30, 0x94, 0xa3, 0xbb, 0x3e, 0x34, 0xa0, 0x63, 0xc4, 0x0e, 0xce, 0x30,
            0x5a, 0x92, 0x76, 0xf8, 0x61, 0x9d, 0x89, 0x1b, 0x55, 0x82, 0xcf, 0x2f, 0x8d, 0xe3,
            0x64, 0x64, 0xbf, 0xdf
        ]
    );
}
