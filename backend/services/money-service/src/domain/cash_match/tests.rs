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

impl Book {
    fn inventory(&self) -> Inventory<'_> {
        Inventory {
            source: "bank",
            target: &self.expected.id,
            anchor: Some(&self.anchor),
            expected: std::slice::from_ref(&self.expected),
        }
    }

    fn received(&self) -> &[Issued] {
        std::slice::from_ref(&self.issued)
    }
}

fn day(postings: &[Expected]) -> LedgerDay<'_> {
    let credits: i128 = postings.iter().map(|p| i128::from(p.amount).max(0)).sum();
    let debits: i128 = postings
        .iter()
        .map(|p| (-i128::from(p.amount)).max(0))
        .sum();
    let scope = crate::domain::cash_bridge::Scope {
        account: "settlement",
        currency: "KRW",
        day: id().day,
        cut_off: id().day.with_hms(15, 0, 0).unwrap().assume_utc(),
        revision: id().revision,
    };
    LedgerDay {
        scope,
        controls: LedgerControls::capture(scope, postings),
        opening: 500,
        closing: i64::try_from(500 + credits - debits).unwrap(),
        count: postings.len(),
        credits,
        debits,
        postings,
        batches: &[],
    }
}

#[test]
fn an_empty_day_requires_both_sources_and_independent_controls() {
    let book = Book::new(vec![], 0, 0);
    assert_eq!(
        shadow(book.inventory(), book.received(), None),
        Err(Problem::SourceIncomplete)
    );
    assert_eq!(
        shadow(book.inventory(), &[], Some(day(&[]))),
        Err(Problem::SourceIncomplete)
    );
    let mut ledger = day(&[]);
    ledger.count = 2;
    ledger.credits = 200;
    ledger.debits = 200;
    assert_eq!(
        shadow(book.inventory(), book.received(), Some(ledger)),
        Err(Problem::SourceIncomplete)
    );
    let report = shadow(book.inventory(), book.received(), Some(day(&[]))).unwrap();
    assert_eq!(report.matched, 0);
    assert!(report.exceptions.is_empty());
}

fn posting(n: i64, request: &str, amount: i64) -> Expected {
    Expected {
        request_id: request.into(),
        ..expected(n, amount)
    }
}

#[test]
fn matching_ledger_and_bank_totals_can_hide_disjoint_movements() {
    use crate::domain::{BankSide, ComparisonOutcome, LedgerSide, compare_balances};
    let book = Book::new(
        vec![line(10, "pay", 100), line(11, "return", -100)],
        100,
        100,
    );
    let postings = [posting(1, "other", 100), posting(2, "reversal", -100)];
    let ledger = day(&postings);
    assert_eq!(
        compare_balances(
            &BankSide {
                closing_balance: book.issued.statement.closing,
                ..Default::default()
            },
            &LedgerSide {
                openings: ledger.opening,
                other: ledger.closing - ledger.opening,
                ..Default::default()
            }
        )
        .outcome,
        ComparisonOutcome::Agrees
    );
    let report = shadow(book.inventory(), book.received(), Some(ledger)).unwrap();
    assert_eq!(
        (report.matched, report.opening_gap, report.closing_gap),
        (0, 0, 0)
    );
    assert_eq!(
        report.exceptions,
        ["pay", "return", "other", "reversal"]
            .into_iter()
            .map(|r| (r, Problem::Unmatched))
            .collect()
    );
}

#[test]
fn a_gap_of_150_among_payouts_of_100_200_and_300_stays_visible() {
    use crate::domain::{BankSide, ComparisonOutcome, LedgerSide, compare_balances};
    let book = Book::new(
        vec![
            line(10, "one", 100),
            line(11, "two", 200),
            line(12, "three", 150),
        ],
        450,
        0,
    );
    let postings = [
        posting(1, "one", 100),
        posting(2, "two", 200),
        posting(3, "three", 300),
    ];
    let ledger = day(&postings);
    assert_eq!(
        compare_balances(
            &BankSide {
                closing_balance: book.issued.statement.closing,
                moved_payouts: 450,
                ..Default::default()
            },
            &LedgerSide {
                openings: ledger.opening,
                payouts: 600,
                payouts_not_confirmed: 600,
                ..Default::default()
            }
        )
        .outcome,
        ComparisonOutcome::Explained
    );
    let report = shadow(book.inventory(), book.received(), Some(ledger)).unwrap();
    assert_eq!((report.matched, report.closing_gap), (2, 150));
    assert_eq!(
        report.exceptions,
        [("three", Problem::AmountMismatch)].into()
    );
}

#[test]
fn stale_revisions_changed_content_and_unverified_closes_stop_the_report() {
    let book = Book::new(vec![line(10, "pay", 100)], 100, 0);
    let postings = [expected(1, 100)];
    for change in [
        |i: &mut ExpectedIssue| i.id.revision += 1,
        |i: &mut ExpectedIssue| i.digest[0] ^= 1,
        |i: &mut ExpectedIssue| i.document.push('x'),
    ] {
        let mut current = book.expected.clone();
        change(&mut current);
        let inventory = Inventory {
            expected: std::slice::from_ref(&current),
            target: &current.id,
            ..book.inventory()
        };
        let mut ledger = day(&postings);
        ledger.scope.revision = current.id.revision;
        assert_eq!(
            shadow(inventory, book.received(), Some(ledger)),
            Err(Problem::SourceIncomplete)
        );
    }
    for change in [
        |d: &mut LedgerDay<'_>| d.scope.cut_off += time::Duration::NANOSECOND,
        |d: &mut LedgerDay<'_>| d.scope.revision += 1,
        |d: &mut LedgerDay<'_>| d.closing += 1,
        |d: &mut LedgerDay<'_>| d.count += 1,
        |d: &mut LedgerDay<'_>| {
            d.credits += 1;
            d.debits += 1;
        },
    ] {
        let mut ledger = day(&postings);
        change(&mut ledger);
        assert_eq!(
            shadow(book.inventory(), book.received(), Some(ledger)),
            Err(Problem::SourceIncomplete)
        );
    }
}

#[test]
fn one_posting_or_movement_cannot_back_two_requests_in_the_same_report() {
    let book = Book::new(vec![line(10, "pay", 100), line(11, "other", 100)], 200, 0);
    for change in [
        |p: &mut Expected| p.line_id = 1,
        |p: &mut Expected| p.movement = "move-1".into(),
        |p: &mut Expected| p.account = "other".into(),
        |p: &mut Expected| p.currency = "USD".into(),
    ] {
        let mut postings = [expected(1, 100), posting(2, "other", 100)];
        change(&mut postings[1]);
        assert_eq!(
            shadow(book.inventory(), book.received(), Some(day(&postings))),
            Err(Problem::SourceIncomplete)
        );
    }
}

#[test]
fn a_late_return_and_batch_evidence_resolve_only_their_own_requests() {
    let book = Book::new(
        vec![
            line(10, "pay", 100),
            line(11, "pay", 200),
            line(12, "return", -300),
        ],
        300,
        300,
    );
    let postings = [expected(1, 300), posting(2, "return", -300)];
    let first = shadow(book.inventory(), book.received(), Some(day(&postings[..1]))).unwrap();
    assert_eq!(
        first.exceptions,
        [("pay", Problem::Ambiguous), ("return", Problem::Unmatched)].into()
    );
    let exact = batch(&[11, 10], &[1]);
    let batches = [("pay", &exact)];
    let report = shadow(
        book.inventory(),
        book.received(),
        Some(LedgerDay {
            batches: &batches,
            ..day(&postings)
        }),
    )
    .unwrap();
    assert_eq!(report.matched, 2);
    assert!(report.exceptions.is_empty());
    let reversed = [posting(2, "return", -300), expected(1, 300)];
    let mut reordered = book.issued.clone();
    reordered.statement.lines.reverse();
    let received = [reordered, book.issued.clone()];
    assert_eq!(
        shadow(
            book.inventory(),
            &received,
            Some(LedgerDay {
                batches: &batches,
                postings: &reversed,
                ..day(&postings)
            })
        )
        .unwrap(),
        report
    );
    let wrong = batch(&[10], &[1]);
    assert_eq!(
        shadow(
            book.inventory(),
            book.received(),
            Some(LedgerDay {
                batches: &[("pay", &wrong)],
                ..day(&postings)
            })
        )
        .unwrap()
        .exceptions,
        [("pay", Problem::Ambiguous)].into()
    );
    let mut another = batch(&[12], &[2]);
    another.id = "another".into();
    for (extra, evidence) in [("pay", &another), ("unknown", &another), ("return", &wrong)] {
        assert_eq!(
            shadow(
                book.inventory(),
                book.received(),
                Some(LedgerDay {
                    batches: &[("pay", &exact), (extra, evidence)],
                    ..day(&postings)
                })
            ),
            Err(Problem::SourceIncomplete)
        );
    }
}

#[test]
fn matching_every_request_does_not_hide_an_opening_gap_or_overflow_it() {
    let book = Book::new(vec![], 0, 0);
    let ledger = LedgerDay {
        opening: i64::MIN,
        closing: i64::MIN,
        ..day(&[])
    };
    let report = shadow(book.inventory(), book.received(), Some(ledger)).unwrap();
    let gap = i128::from(i64::MIN) - 500;
    assert_eq!((report.opening_gap, report.closing_gap), (gap, gap));
    assert!(report.exceptions.is_empty());
}

#[test]
fn a_substituted_ledger_identity_cannot_pass_on_request_and_amount_alone() {
    let book = Book::new(vec![line(10, "pay", 100)], 100, 0);
    let original = [expected(1, 100)];
    for change in [
        |p: &mut Expected| p.line_id = 2,
        |p: &mut Expected| p.entry_key = "entry-2".into(),
        |p: &mut Expected| p.movement = "move-2".into(),
    ] {
        let mut changed = [expected(1, 100)];
        change(&mut changed[0]);
        let ledger = LedgerDay {
            postings: &changed,
            ..day(&original)
        };
        assert_eq!(
            shadow(book.inventory(), book.received(), Some(ledger)),
            Err(Problem::SourceIncomplete)
        );
    }
}

#[test]
fn unchanged_totals_cannot_hide_reassigned_lines_requests_or_amounts() {
    let book = Book::new(vec![line(10, "pay", 100), line(11, "other", 100)], 200, 0);
    let original = [expected(1, 100), posting(2, "other", 100)];
    for changed in [
        [
            Expected {
                line_id: 2,
                ..expected(1, 100)
            },
            Expected {
                line_id: 1,
                ..posting(2, "other", 100)
            },
        ],
        [posting(1, "other", 100), expected(2, 100)],
        [expected(1, 90), posting(2, "other", 110)],
    ] {
        let ledger = LedgerDay {
            postings: &changed,
            ..day(&original)
        };
        assert_eq!(
            shadow(book.inventory(), book.received(), Some(ledger)),
            Err(Problem::SourceIncomplete)
        );
    }
}

#[test]
fn even_an_empty_ledger_needs_controls_for_the_exact_statement_scope() {
    let book = Book::new(vec![], 0, 0);
    use crate::domain::cash_bridge::Scope;

    let current = day(&[]).scope;
    for alter in [
        |scope: &mut Scope<'_>| scope.account = "another",
        |scope: &mut Scope<'_>| scope.currency = "USD",
        |scope: &mut Scope<'_>| scope.day = scope.day.previous_day().unwrap(),
        |scope: &mut Scope<'_>| scope.cut_off -= time::Duration::SECOND,
        |scope: &mut Scope<'_>| scope.revision -= 1,
    ] {
        let mut stale = current;
        alter(&mut stale);
        let ledger = LedgerDay {
            controls: LedgerControls::capture(stale, &[]),
            ..day(&[])
        };
        assert_eq!(
            shadow(book.inventory(), book.received(), Some(ledger)),
            Err(Problem::SourceIncomplete)
        );
    }
}
