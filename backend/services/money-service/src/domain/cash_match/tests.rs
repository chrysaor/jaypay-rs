use super::*;
use crate::domain::statement::{
    Anchor, Controls, ExpectedIssue, Issued, PriorClose, Statement, verify_chain,
};
use time::{Date, Month};

fn id() -> StatementId {
    StatementId {
        account: "settlement".into(),
        currency: "KRW".into(),
        day: Date::from_calendar_date(2026, Month::January, 1).unwrap(),
        revision: 2,
    }
}

fn line(transaction_number: i64, request: &str, amount: i64) -> Line {
    Line {
        source: id(),
        transaction_number,
        request_id: request.into(),
        amount,
        booked_at: id().day.midnight().assume_utc(),
    }
}

fn expected(line_id: i64, amount: i64) -> Expected {
    Expected {
        movement: format!("move-{line_id}"),
        account: id().account,
        currency: id().currency,
        request_id: "pay".into(),
        line_id,
        entry_key: format!("entry-{line_id}"),
        amount,
    }
}

fn batch(transactions: &[i64], movements: &[i64]) -> Batch {
    Batch {
        id: "batch".into(),
        transactions: transactions.to_vec(),
        movements: movements.iter().map(|n| format!("move-{n}")).collect(),
    }
}

struct Book {
    anchor: Anchor,
    expected: ExpectedIssue,
    issued: Issued,
}

impl Book {
    fn new(lines: Vec<Line>, credits: i64, debits: i64) -> Self {
        let issued = Issued {
            source: "bank".into(),
            document: "statement-2".into(),
            controls: Controls {
                id: id(),
                count: lines.len(),
                credits: credits.into(),
                debits: debits.into(),
            },
            statement: Statement {
                id: id(),
                opening: 500,
                closing: 500 + credits - debits,
                lines,
            },
        };
        Self {
            anchor: Anchor {
                source: "bank".into(),
                reference: "prior-close".into(),
                close: PriorClose {
                    account: id().account,
                    currency: id().currency,
                    day: id().day.previous_day().unwrap(),
                    balance: 500,
                },
            },
            expected: ExpectedIssue {
                id: id(),
                document: "statement-2".into(),
                digest: issued.digest(),
            },
            issued,
        }
    }

    fn verified(&self) -> Option<Verified<'_>> {
        verify_chain(
            "bank",
            &id(),
            Some(&self.anchor),
            std::slice::from_ref(&self.expected),
            std::slice::from_ref(&self.issued),
        )
    }

    fn problem(&self, candidates: &[Expected], batch: Option<&Batch>) -> Option<Problem> {
        match_request(self.verified(), "pay", candidates, batch).err()
    }
}

#[test]
fn a_matching_amount_cannot_replace_missing_source_evidence() {
    let candidates = [expected(1, 300)];
    assert_eq!(
        match_request(None, "pay", &candidates, None).err(),
        Some(Problem::SourceIncomplete)
    );
    let mut book = Book::new(vec![line(10, "other", 300)], 300, 0);
    book.issued.statement.lines[0].request_id = "pay".into();
    assert_eq!(
        book.problem(&candidates, None),
        Some(Problem::SourceIncomplete)
    );
}

#[test]
fn a_return_is_a_separate_movement_and_a_late_posting_can_be_matched_on_replay() {
    let book = Book::new(
        vec![line(10, "pay", -300), line(11, "return", 300)],
        300,
        300,
    );
    assert_eq!(book.problem(&[], None), Some(Problem::Unmatched));
    assert_eq!(book.problem(&[expected(1, -300)], None), None);
    let mut returned = expected(2, 300);
    returned.request_id = "return".into();
    assert!(match_request(book.verified(), "return", &[returned], None).is_ok());
}

#[test]
fn the_same_amount_cannot_substitute_for_the_right_identity() {
    let book = Book::new(vec![line(10, "pay", 300)], 300, 0);
    for change in [
        |e: &mut Expected| e.account = "other".into(),
        |e: &mut Expected| e.currency = "USD".into(),
        |e: &mut Expected| e.request_id = "other".into(),
    ] {
        let mut candidate = expected(1, 300);
        change(&mut candidate);
        assert_eq!(book.problem(&[candidate], None), Some(Problem::Unmatched));
    }
    let other = Book::new(vec![line(10, "other", 300)], 300, 0);
    assert_eq!(
        other.problem(&[expected(1, 300)], None),
        Some(Problem::Unmatched)
    );
    for amount in [-300, 299, 301] {
        assert_eq!(
            book.problem(&[expected(1, amount)], None),
            Some(Problem::AmountMismatch)
        );
    }
}

#[test]
fn a_stale_or_duplicate_line_invalidates_the_whole_statement() {
    let mut book = Book::new(vec![line(10, "pay", 300), line(11, "other", 100)], 400, 0);
    book.issued.statement.lines[1].source.revision = 1;
    book.expected.digest = book.issued.digest();
    assert_eq!(
        book.problem(&[expected(1, 300)], None),
        Some(Problem::SourceIncomplete)
    );
    book.issued.statement.lines[1].source.revision = 2;
    book.issued.statement.lines[1].transaction_number = 10;
    book.expected.digest = book.issued.digest();
    assert_eq!(
        book.problem(&[expected(1, 300)], None),
        Some(Problem::SourceIncomplete)
    );
}

#[test]
fn one_bank_line_needs_the_exact_set_of_expected_movements() {
    let book = Book::new(vec![line(10, "pay", -300)], 0, 300);
    let parts = [expected(1, -100), expected(2, -200)];
    assert_eq!(book.problem(&parts, None), Some(Problem::Ambiguous));
    let exact = batch(&[10], &[2, 1]);
    assert_eq!(book.problem(&parts, Some(&exact)), None);
    for wrong in [
        batch(&[10], &[1]),
        batch(&[11], &[1, 2]),
        batch(&[10], &[1, 3]),
    ] {
        assert_eq!(book.problem(&parts, Some(&wrong)), Some(Problem::Ambiguous));
    }
    for amounts in [[-100, -201], [-400, 100]] {
        let parts = [expected(1, amounts[0]), expected(2, amounts[1])];
        assert_eq!(
            book.problem(&parts, Some(&exact)),
            Some(Problem::AmountMismatch)
        );
    }
}

#[test]
fn a_movement_or_ledger_line_cannot_be_spent_twice_in_a_batch() {
    let book = Book::new(vec![line(10, "pay", 300)], 300, 0);
    for change in [
        |e: &mut Expected| e.movement = "move-1".into(),
        |e: &mut Expected| e.line_id = 1,
    ] {
        let mut parts = [expected(1, 100), expected(2, 200)];
        change(&mut parts[1]);
        assert_eq!(
            book.problem(&parts, Some(&batch(&[10], &[1, 2]))),
            Some(Problem::SourceIncomplete)
        );
    }
}

#[test]
fn several_bank_lines_require_one_posting_and_a_documented_batch() {
    let book = Book::new(vec![line(10, "pay", 100), line(11, "pay", 200)], 300, 0);
    let single = [expected(1, 300)];
    let exact = batch(&[11, 10], &[1]);
    assert_eq!(book.problem(&single, None), Some(Problem::Ambiguous));
    assert_eq!(book.problem(&single, Some(&exact)), None);
    assert_eq!(
        book.problem(&single, Some(&batch(&[10, 12], &[1]))),
        Some(Problem::Ambiguous)
    );
    let many = [expected(1, 100), expected(2, 200)];
    assert_eq!(
        book.problem(&many, Some(&batch(&[10, 11], &[1, 2]))),
        Some(Problem::Ambiguous)
    );
    let mixed = Book::new(vec![line(10, "pay", 400), line(11, "pay", -100)], 400, 100);
    assert_eq!(
        mixed.problem(&single, Some(&exact)),
        Some(Problem::AmountMismatch)
    );
}

fn requested(line_id: i64, request: &str, amount: i64) -> Expected {
    Expected {
        request_id: request.into(),
        ..expected(line_id, amount)
    }
}

fn matched_alone(book: &Book, posted: &Expected) -> Option<Problem> {
    match_request(
        book.verified(),
        &posted.request_id,
        std::slice::from_ref(posted),
        None,
    )
    .err()
}

#[test]
fn equal_totals_do_not_match_movements_of_other_requests() {
    let book = Book::new(
        vec![line(10, "pay", 100), line(11, "return", -100)],
        100,
        100,
    );
    for posted in [requested(1, "other", 100), requested(2, "reversal", -100)] {
        assert_eq!(matched_alone(&book, &posted), Some(Problem::Unmatched));
    }
}

#[test]
fn a_gap_of_150_among_payouts_of_100_200_and_300_stays_on_its_own_request() {
    let book = Book::new(
        vec![
            line(10, "one", 100),
            line(11, "two", 200),
            line(12, "three", 150),
        ],
        450,
        0,
    );
    assert_eq!(matched_alone(&book, &requested(1, "one", 100)), None);
    assert_eq!(matched_alone(&book, &requested(2, "two", 200)), None);
    assert_eq!(
        matched_alone(&book, &requested(3, "three", 300)),
        Some(Problem::AmountMismatch)
    );
}

#[test]
fn a_statement_that_is_not_the_expected_one_matches_nothing() {
    for change in [
        |issue: &mut ExpectedIssue| issue.id.revision += 1,
        |issue: &mut ExpectedIssue| issue.digest[0] ^= 1,
        |issue: &mut ExpectedIssue| issue.document.push('x'),
    ] {
        let mut book = Book::new(vec![line(10, "pay", 100)], 100, 0);
        change(&mut book.expected);
        assert_eq!(
            book.problem(&[expected(1, 100)], None),
            Some(Problem::SourceIncomplete)
        );
    }
}
