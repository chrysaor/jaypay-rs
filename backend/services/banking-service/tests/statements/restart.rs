use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use banking_service::{
    adapter::bank::PretendBank,
    application::{StatementAnswer, Statements},
    domain::StatementIssue,
};
use jaypay_common::metrics::Metrics;
use time::{Date, Time};

use super::Books;

struct PanicsOnce {
    bank: PretendBank,
    panicked: AtomicBool,
}

impl Statements for PanicsOnce {
    async fn statement(&self, account: &str, day: Date) -> StatementAnswer {
        assert!(
            self.panicked.swap(true, Ordering::SeqCst),
            "the first statement the bank gives ends the worker"
        );
        self.bank.statement(account, day).await
    }

    async fn issues(&self, account: &str, from: Date, to: Date) -> Option<Vec<StatementIssue>> {
        self.bank.issues(account, from, to).await
    }
}

#[tokio::test]
async fn a_reconciliation_of_the_statements_that_panics_starts_again_and_reconciles_the_day() {
    let books = Books::start().await;
    let day = books.day(1).await;
    books.received_on(day, 200).await;
    let metrics = Metrics::default();
    let reconciliation = Arc::new(banking_service::reconciliation(
        books.database.clone(),
        PanicsOnce {
            bank: PretendBank::new(books.database.clone(), crate::support::business_zone()),
            panicked: AtomicBool::new(false),
        },
        crate::support::business_zone(),
        Time::MIDNIGHT,
        banking_service::STATEMENT_RECHECK_DAYS_UNSET,
        &metrics,
    ));

    banking_service::reconcile_statements_in_background(
        &reconciliation,
        &metrics,
        Duration::from_millis(50),
        Duration::from_millis(10),
    );

    let mut reconciled = false;
    for _ in 0..150 {
        reconciled = !reconciliation.revisions(day).await.unwrap().is_empty();
        if reconciled {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let served = metrics.encode();
    assert!(reconciled, "the statements were never reconciled again");
    assert!(
        served.contains("\njaypay_worker_panics_total{worker=\"reconcile-bank-statements\"} 1\n"),
        "{served}"
    );
}
