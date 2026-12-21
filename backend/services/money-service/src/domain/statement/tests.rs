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

const SOURCE: &str = "test-bank";

fn issue(offset: i64) -> Issued {
    let (mut controls, _, mut statement) = evidence();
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

fn anchor() -> Anchor {
    Anchor {
        source: SOURCE.into(),
        reference: "opening-record".into(),
        close: evidence().1,
    }
}

#[test]
fn a_complete_replay_of_an_old_revision_cannot_replace_the_current_issue() {
    let current = issue(0);
    let pinned = [expected(&current)];
    for revision in [1, 3] {
        let mut other = current.clone();
        other.controls.id.revision = revision;
        other.statement.id.revision = revision;
        for line in &mut other.statement.lines {
            line.source.revision = revision;
        }
        assert!(complete(
            &other.controls,
            Some(&anchor().close),
            Some(&other.statement)
        ));
        assert!(verify_chain(SOURCE, &identity(), Some(&anchor()), &pinned, &[other]).is_none());
    }
}

#[test]
fn substituting_a_request_preserves_the_totals_but_invalidates_the_source() {
    let mut received = issue(0);
    let pinned = [expected(&received)];
    received.statement.lines[0].request_id = "substitute".into();
    assert!(complete(
        &received.controls,
        Some(&anchor().close),
        Some(&received.statement)
    ));
    assert!(verify_chain(SOURCE, &identity(), Some(&anchor()), &pinned, &[received]).is_none());
}

#[test]
fn a_reordered_replay_is_harmless_but_a_conflict_in_either_order_invalidates_the_chain() {
    let first = issue(0);
    let second = issue(1);
    let target = &second.statement.id;
    let pinned = [expected(&second), expected(&first)];
    let mut replay = first.clone();
    replay.statement.lines.reverse();
    assert_eq!(first.digest(), replay.digest());
    let mut received = [second.clone(), replay, first];
    assert!(verify_chain(SOURCE, target, Some(&anchor()), &pinned, &received).is_some());
    received[1].statement.lines[0].booked_at += Duration::NANOSECOND;
    assert!(verify_chain(SOURCE, target, Some(&anchor()), &pinned, &received).is_none());
    received.reverse();
    assert!(verify_chain(SOURCE, target, Some(&anchor()), &pinned, &received).is_none());
}

#[test]
fn the_chain_needs_an_independent_anchor_and_the_requested_source_and_target() {
    let received = [issue(0)];
    let pinned = [expected(&received[0])];
    let target = identity();
    let valid = |source: &str, id: &StatementId, prior: Option<&Anchor>| {
        verify_chain(source, id, prior, &pinned, &received).is_some()
    };
    assert!(valid(SOURCE, &target, Some(&anchor())));
    assert!(!valid(SOURCE, &target, None));
    assert!(!valid("other", &target, Some(&anchor())));
    for change in [
        |a: &mut Anchor| a.reference = " ".into(),
        |a: &mut Anchor| a.source = "other".into(),
        |a: &mut Anchor| a.close.balance += 1,
        |a: &mut Anchor| a.close.account = "other".into(),
        |a: &mut Anchor| a.close.currency = "USD".into(),
        |a: &mut Anchor| a.close.day = day(),
    ] {
        let mut prior = anchor();
        change(&mut prior);
        assert!(!valid(SOURCE, &target, Some(&prior)));
    }
    for change in [
        |id: &mut StatementId| id.revision += 1,
        |id: &mut StatementId| id.account = "other".into(),
        |id: &mut StatementId| id.currency = "USD".into(),
        |id: &mut StatementId| id.day += Duration::DAY,
    ] {
        let mut other = target.clone();
        change(&mut other);
        assert!(!valid(SOURCE, &other, Some(&anchor())));
    }
}

#[test]
fn each_day_requires_one_expected_issue_and_no_unrequested_dates() {
    let received = [issue(0), issue(1), issue(2)];
    let pinned = received.each_ref().map(expected);
    let valid = |inventory: &[ExpectedIssue], answers: &[Issued]| {
        verify_chain(
            SOURCE,
            &received[1].statement.id,
            Some(&anchor()),
            inventory,
            answers,
        )
        .is_some()
    };
    assert!(valid(&pinned[..2], &received[..2]));
    assert!(!valid(&[], &[]));
    assert!(!valid(&pinned, &received));
    assert!(!valid(&pinned[..2], &received));
    assert!(!valid(&pinned[..2], &received[1..2]));
    assert!(!valid(&pinned[1..2], &received[1..2]));
    let duplicate = [pinned[0].clone(), pinned[0].clone(), pinned[1].clone()];
    assert!(!valid(&duplicate, &received[..2]));
    let mut wrong = pinned.clone();
    wrong[0].document.push('x');
    assert!(!valid(&wrong[..2], &received[..2]));
}

#[test]
fn even_a_pinned_digest_cannot_excuse_a_broken_chain_or_a_reused_transaction() {
    for change in [
        |i: &mut Issued| i.source = "other".into(),
        |i: &mut Issued| i.document = " ".into(),
        |i: &mut Issued| i.document = "day-0".into(),
        |i: &mut Issued| i.controls.credits += 1,
        |i: &mut Issued| i.statement.lines[0].transaction_number = 1,
        |i: &mut Issued| {
            i.statement.opening += 1;
            i.statement.closing += 1;
        },
    ] {
        let mut received = [issue(0), issue(1)];
        change(&mut received[1]);
        let pinned = received.each_ref().map(expected);
        assert!(
            verify_chain(
                SOURCE,
                &received[1].statement.id,
                Some(&anchor()),
                &pinned,
                &received
            )
            .is_none()
        );
    }
}

#[test]
fn a_missing_day_is_not_an_empty_statement_even_if_balances_join() {
    let first = issue(0);
    let mut idle = issue(1);
    idle.controls.count = 0;
    idle.controls.credits = 0;
    idle.controls.debits = 0;
    idle.statement.lines.clear();
    idle.statement.closing = idle.statement.opening;
    let mut last = issue(2);
    last.statement.opening -= 100;
    last.statement.closing -= 100;
    let target = last.statement.id.clone();
    let received = [first, last, idle];
    let pinned = received.each_ref().map(expected);
    assert!(verify_chain(SOURCE, &target, Some(&anchor()), &pinned, &received).is_some());
    assert!(
        verify_chain(
            SOURCE,
            &target,
            Some(&anchor()),
            &pinned[..2],
            &received[..2]
        )
        .is_none()
    );
}

#[test]
fn the_statement_digest_agrees_with_the_independent_v1_fixture() {
    let (controls, _, statement) = evidence();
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
