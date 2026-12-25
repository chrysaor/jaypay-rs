use std::{sync::Arc, time::Duration};

use super::{Books, Metrics, PretendBank, RunOutcome, StatementAnswer, Statements, difference};
use banking_service::domain::StatementIssue;
use time::{Date, Time};
use tokio::{sync::Notify, time::timeout};

#[derive(Default)]
struct Pause {
    read: Notify,
    resume: Notify,
    returned: Notify,
}

impl Pause {
    async fn after_read(&self) {
        timeout(Duration::from_secs(15), self.read.notified())
            .await
            .unwrap();
    }

    async fn release(&self) {
        self.resume.notify_one();
        timeout(Duration::from_secs(15), self.returned.notified())
            .await
            .unwrap();
    }
}

struct DelayedBank {
    bank: PretendBank,
    day: Date,
    pause: Arc<Pause>,
    expected_balance: i64,
}

impl Statements for DelayedBank {
    async fn statement(&self, account: &str, day: Date) -> StatementAnswer {
        let answer = self.bank.statement(account, day).await;
        if day == self.day {
            let StatementAnswer::Issued(statement, _) = &answer else {
                panic!("the delayed statement was not issued");
            };
            assert_eq!(statement.closing_balance, self.expected_balance);
            self.pause.read.notify_one();
            self.pause.resume.notified().await;
            self.pause.returned.notify_one();
        }
        answer
    }

    async fn issues(&self, account: &str, from: Date, to: Date) -> Option<Vec<StatementIssue>> {
        self.bank.issues(account, from, to).await
    }
}

fn delayed(
    books: &Books,
    day: Date,
    pause: &Arc<Pause>,
    expected_balance: i64,
    reconcile_at: Time,
) -> super::web::Reconciliation<DelayedBank> {
    banking_service::reconciliation(
        books.database.clone(),
        DelayedBank {
            bank: PretendBank::new(books.database.clone(), crate::support::business_zone()),
            day,
            pause: pause.clone(),
            expected_balance,
        },
        crate::support::business_zone(),
        reconcile_at,
        banking_service::STATEMENT_RECHECK_DAYS_UNSET,
        &Metrics::default(),
    )
}

#[tokio::test]
async fn a_late_first_answer_to_a_person_uses_the_revision_another_instance_kept() {
    let books = Books::start().await;
    let day = books.day(2).await;
    let paid = books.paid_on(day, 300).await;
    let pause = Arc::new(Pause::default());
    let older = delayed(&books, day, &pause, -300, Time::MIDNIGHT);
    let (late, ()) = tokio::join!(older.reconcile(day), async {
        pause.after_read().await;
        PretendBank::new(books.database.clone(), crate::support::business_zone())
            .correct_booking(&paid, Some(310))
            .await;
        assert_eq!(
            books.reconcile(day).await.outcome,
            RunOutcome::DifferencesFound
        );
        pause.release().await;
    });
    let run = late.unwrap().unwrap();
    assert_eq!(run.revision, Some(1));
    assert_eq!(run.outcome, RunOutcome::DifferencesFound);
    assert_eq!(books.reconciliation.revisions(day).await.unwrap().len(), 1);
    assert_eq!(
        books.differences().await,
        [difference(
            &paid,
            "AMOUNT_DIFFERS",
            "OPEN",
            Some(-300),
            Some(-310)
        )]
    );
}

async fn concurrent_rechecks(correct: bool) {
    let books = Books::start().await;
    let day = books.day(2).await;
    let paid = books.paid_on(day, 300).await;
    books.reconcile(day).await;
    books.reconciled_a_day_ago(day).await;
    let pause = Arc::new(Pause::default());
    let older = delayed(&books, day, &pause, -300, Time::MIDNIGHT);
    let (late, kept) = tokio::join!(older.reconcile_due_days(), async {
        pause.after_read().await;
        if correct {
            PretendBank::new(books.database.clone(), crate::support::business_zone())
                .correct_booking(&paid, Some(310))
                .await;
        }
        books.reconciliation.reconcile_due_days().await.unwrap();
        let kept = books.reconciliation.revisions(day).await.unwrap();
        assert_eq!(kept.len(), if correct { 2 } else { 1 });
        pause.release().await;
        kept
    });
    let late = late.unwrap();
    let run = books.run_of(day).await;
    assert_eq!(run["revision"], kept[0].revision);
    assert_eq!(run["rechecks"], 1);
    assert_eq!(books.reconciliation.revisions(day).await.unwrap(), kept);
    assert!(!late.iter().any(|run| run.day == day));
    if correct {
        assert_eq!(
            books.differences().await,
            [difference(
                &paid,
                "AMOUNT_DIFFERS",
                "OPEN",
                Some(-300),
                Some(-310)
            )]
        );
        books.reconciled_a_day_ago(day).await;
        PretendBank::new(books.database.clone(), crate::support::business_zone())
            .correct_booking(&paid, Some(300))
            .await;
        books.reconciliation.reconcile_due_days().await.unwrap();
        let next = books.run_of(day).await;
        assert_eq!(next["revision"], 3);
        assert_eq!(next["rechecks"], 2);
        assert_eq!(
            books.differences().await,
            [difference(
                &paid,
                "AMOUNT_DIFFERS",
                "RESOLVED",
                Some(-300),
                Some(-310)
            )]
        );
    }
}

#[tokio::test]
async fn an_old_recheck_cannot_replace_a_correction_that_committed_first() {
    concurrent_rechecks(true).await;
}

#[tokio::test]
async fn two_instances_rechecking_an_unchanged_statement_count_one_recheck() {
    concurrent_rechecks(false).await;
}

#[tokio::test]
async fn a_correction_arriving_after_an_unchanged_commit_cannot_spend_the_last_recheck_again() {
    let books = Books::start().await;
    let now: time::PrimitiveDateTime = sqlx::query_scalar("SELECT now() AT TIME ZONE $1")
        .bind(crate::support::business_zone().name().to_owned())
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    let reconcile_at = now.time() - time::Duration::hours(12);
    let day = banking_service::domain::last_due_day(now, reconcile_at)
        - time::Duration::days(i64::from(banking_service::STATEMENT_RECHECK_DAYS_UNSET));
    let paid = books.paid_on(day, 300).await;
    books.reconcile(day).await;
    books.reconciled_a_day_ago(day).await;
    let kept = books.reconciliation.revisions(day).await.unwrap();
    let first = Arc::new(Pause::default());
    let second = Arc::new(Pause::default());
    let unchanged = delayed(&books, day, &first, -300, reconcile_at);
    let corrected = delayed(&books, day, &second, -310, reconcile_at);
    let ((), late) = tokio::join!(
        async {
            unchanged.reconcile_due_days().await.unwrap();
            assert_eq!(books.run_of(day).await["rechecks"], 1);
            second.release().await;
        },
        async {
            first.after_read().await;
            let bank = PretendBank::new(books.database.clone(), crate::support::business_zone());
            bank.correct_booking(&paid, Some(310)).await;
            let (late, ()) = tokio::join!(
                super::support::logged(corrected.reconcile_due_days()),
                async {
                    second.after_read().await;
                    first.release().await;
                }
            );
            assert!(late.1.text().contains("Concurrent bank answers differ"));
            late.0.unwrap()
        }
    );
    assert!(!late.iter().any(|run| run.day == day));
    assert_eq!(books.run_of(day).await["rechecks"], 1);
    assert_eq!(books.reconciliation.revisions(day).await.unwrap(), kept);
    assert!(books.differences().await.is_empty());
}
