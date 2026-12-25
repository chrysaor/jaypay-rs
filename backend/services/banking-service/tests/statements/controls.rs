use jaypay_business_zone::BusinessZone;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use super::{Books, Metrics, PretendBank, RunOutcome, StatementAnswer, Statements};
use banking_service::domain::{Statement, StatementControls, StatementIssue, StatementLine};
use time::OffsetDateTime;
use time::{Date, Duration, Time};

fn line(transaction_number: i64, amount: i64) -> StatementLine {
    StatementLine {
        transaction_number,
        request_id: "same-request".to_owned(),
        amount,
        booked_at: OffsetDateTime::UNIX_EPOCH,
    }
}

#[test]
fn a_repeated_transaction_number_invalidates_a_balanced_statement() {
    let statement = Statement {
        opening_balance: 1000,
        closing_balance: 1400,
        lines: vec![line(1, 200), line(1, 200)],
    };

    assert!(!statement.adds_up());
}

fn controls() -> StatementControls {
    StatementControls {
        account: "company".to_owned(),
        day: OffsetDateTime::UNIX_EPOCH.date(),
        document: "document-1".to_owned(),
        sequence: 1,
        line_count: 2,
        credits: 200,
        debits: 200,
    }
}

fn verified_in(zone: &str, statement: &Statement, source: &StatementControls) -> bool {
    let zone = BusinessZone::named(zone).unwrap();
    statement.verified_by(source, "company", OffsetDateTime::UNIX_EPOCH.date(), &zone)
}

fn verified(statement: &Statement, source: &StatementControls) -> bool {
    verified_in("Asia/Tokyo", statement, source)
}

#[test]
fn two_bookings_for_one_request_are_evidence_when_the_transaction_numbers_differ() {
    let mut statement = Statement {
        opening_balance: 1000,
        closing_balance: 1000,
        lines: vec![line(1, 200), line(2, -200)],
    };

    assert!(verified(&statement, &controls()));
    statement.lines[1].transaction_number = 1;
    assert!(!verified(&statement, &controls()));
}

#[test]
fn an_empty_day_requires_the_bank_to_confirm_no_bookings() {
    let statement = Statement {
        opening_balance: 1000,
        closing_balance: 1000,
        lines: vec![],
    };
    let empty = StatementControls {
        line_count: 0,
        credits: 0,
        debits: 0,
        ..controls()
    };

    assert!(verified(&statement, &empty));
    assert!(!verified(&statement, &controls()));
}

#[test]
fn the_net_change_cannot_replace_the_count_or_either_gross_total() {
    let statement = Statement {
        opening_balance: 1000,
        closing_balance: 1000,
        lines: vec![line(1, 200), line(2, -200)],
    };

    for source in [
        StatementControls {
            line_count: 4,
            ..controls()
        },
        StatementControls {
            credits: 201,
            ..controls()
        },
        StatementControls {
            debits: 201,
            ..controls()
        },
        StatementControls {
            credits: 201,
            debits: 201,
            ..controls()
        },
    ] {
        assert!(!verified(&statement, &source));
    }
}

#[test]
fn the_bank_must_confirm_the_requested_account_and_day() {
    let statement = Statement {
        opening_balance: 1000,
        closing_balance: 1000,
        lines: vec![line(1, 200), line(2, -200)],
    };
    let source = controls();

    let tokyo = BusinessZone::named("Asia/Tokyo").unwrap();
    assert!(!statement.verified_by(&source, "another", source.day, &tokyo));
    assert!(!statement.verified_by(&source, "company", source.day.next_day().unwrap(), &tokyo));
}

#[test]
fn a_statement_without_a_document_or_a_sequence_of_the_bank_is_not_taken() {
    let statement = Statement {
        opening_balance: 1000,
        closing_balance: 1000,
        lines: vec![line(1, 200), line(2, -200)],
    };

    for source in [
        StatementControls {
            document: " ".to_owned(),
            ..controls()
        },
        StatementControls {
            sequence: 0,
            ..controls()
        },
    ] {
        assert!(!verified(&statement, &source));
    }
}

#[test]
fn a_day_can_move_more_than_a_balance_can_hold_in_each_direction() {
    let statement = Statement {
        opening_balance: 0,
        closing_balance: 0,
        lines: vec![
            line(1, i64::MAX),
            line(2, -i64::MAX),
            line(3, 1),
            line(4, -1),
        ],
    };
    let gross = i128::from(i64::MAX) + 1;
    let source = StatementControls {
        line_count: 4,
        credits: gross,
        debits: gross,
        ..controls()
    };

    assert!(verified(&statement, &source));
}

#[test]
fn the_booking_day_of_the_zone_includes_its_first_instant_but_excludes_the_next_midnight() {
    for (zone, next_midnight) in [("Asia/Tokyo", 15), ("UTC", 24), ("America/New_York", 29)] {
        let mut statement = Statement {
            opening_balance: 1000,
            closing_balance: 1000,
            lines: vec![line(1, 200), line(2, -200)],
        };
        let next_midnight = OffsetDateTime::UNIX_EPOCH + Duration::hours(next_midnight);
        statement.lines[0].booked_at = next_midnight - Duration::days(1);
        statement.lines[1].booked_at = next_midnight - Duration::microseconds(1);
        assert!(verified_in(zone, &statement, &controls()), "{zone}");

        statement.lines[1].booked_at = next_midnight;
        assert!(!verified_in(zone, &statement, &controls()), "{zone}");
    }
}

struct MissingPair {
    bank: PretendBank,
    day: Date,
    calls: Arc<AtomicUsize>,
}

impl Statements for MissingPair {
    async fn statement(&self, account: &str, day: Date) -> StatementAnswer {
        let mut answer = self.bank.statement(account, day).await;
        if self.day == day
            && let StatementAnswer::Issued(statement, _) = &mut answer
        {
            assert_eq!(statement.lines.len(), 2);
            statement.lines.clear();
            assert!(statement.adds_up());
            self.calls.fetch_add(1, Ordering::SeqCst);
        }
        answer
    }

    async fn issues(&self, account: &str, from: Date, to: Date) -> Option<Vec<StatementIssue>> {
        self.bank.issues(account, from, to).await
    }
}

#[tokio::test]
async fn a_missing_pair_neither_creates_a_revision_nor_replaces_one_after_a_good_retry() {
    let books = Books::start().await;
    let day = books.day(2).await;
    books.received_on(day, 200).await;
    books.paid_on(day, 200).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let incomplete = banking_service::reconciliation(
        books.database.clone(),
        MissingPair {
            bank: PretendBank::new(books.database.clone(), crate::support::business_zone()),
            day,
            calls: calls.clone(),
        },
        crate::support::business_zone(),
        Time::MIDNIGHT,
        banking_service::STATEMENT_RECHECK_DAYS_UNSET,
        &Metrics::default(),
    );

    let rejected = incomplete.reconcile(day).await.unwrap().unwrap();
    assert_eq!(rejected.outcome, RunOutcome::StatementDoesNotAddUp);
    assert!(incomplete.revisions(day).await.unwrap().is_empty());
    assert!(books.differences().await.is_empty());

    assert_eq!(books.reconcile(day).await.outcome, RunOutcome::Matched);
    let good = incomplete.revisions(day).await.unwrap();
    assert_eq!(good.len(), 1);
    assert_eq!(good[0].statement.lines.len(), 2);
    assert!(good[0].in_force);

    books.reconciled_a_day_ago(day).await;
    incomplete.reconcile_due_days().await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(incomplete.revisions(day).await.unwrap(), good);
    assert_eq!(books.run_of(day).await["rechecks"], 0);
    assert!(books.differences().await.is_empty());
}
