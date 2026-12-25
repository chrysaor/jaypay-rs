use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use banking_service::domain::{
    BANK, Statement, StatementControls, StatementIssue, StatementLine, statement_digest,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use time::{Date, Duration as Days, Month, Time};
use tokio::sync::Notify;

use super::{Books, COMPANY_BANK_ACCOUNT_NUMBER, PretendBank, StatementAnswer, Statements};

const LISTED_A_DAY_AGO: &str = "UPDATE bank_statement_listed_day SET \
    asked_at = asked_at - interval '1 day', heard_at = heard_at - interval '1 day'";
const ISSUES: &str = "/banking/statement-reconciliation/issues";

fn bank(books: &Books) -> PretendBank {
    PretendBank::new(books.database.clone(), crate::support::business_zone())
}

async fn issued(books: &Books, day: Date) -> (Statement, StatementControls) {
    match bank(books)
        .statement(COMPANY_BANK_ACCOUNT_NUMBER, day)
        .await
    {
        StatementAnswer::Issued(statement, controls) => (statement, controls),
        other => panic!("the bank issued no statement: {other:?}"),
    }
}

async fn listed(books: &Books, from: Date, to: Date) -> Vec<StatementIssue> {
    bank(books)
        .issues(COMPANY_BANK_ACCOUNT_NUMBER, from, to)
        .await
        .unwrap()
}

async fn hold(books: &Books, day: Date) {
    books
        .sql(&format!(
            "INSERT INTO pretend_bank_statement_hold (account, day, until) \
             VALUES ('{COMPANY_BANK_ACCOUNT_NUMBER}', '{day}', NULL)"
        ))
        .await;
}

async fn read_issues(books: &Books, from: Date, to: Date) -> Vec<Value> {
    let (status, body) = books.get(&format!("{ISSUES}?from={from}&to={to}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["account"], COMPANY_BANK_ACCOUNT_NUMBER);
    body["issues"].as_array().unwrap().clone()
}

fn in_force(day: Date) -> String {
    format!("/banking/statement-reconciliation/statements/{day}/in-force")
}

async fn count(books: &Books, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(books.database.pool())
        .await
        .unwrap()
}

#[test]
fn the_digest_of_the_bank_agrees_with_the_independent_v1_fixture() {
    let day = Date::from_calendar_date(2026, Month::January, 1).unwrap();
    let booked_at = day.midnight().assume_utc() - Days::hours(9);
    let line = |transaction_number, amount| StatementLine {
        transaction_number,
        request_id: "same-request".to_owned(),
        amount,
        booked_at,
    };
    let controls = StatementControls {
        account: "settlement".to_owned(),
        day,
        document: "doc-2".to_owned(),
        sequence: 2,
        line_count: 2,
        credits: 300,
        debits: 200,
    };
    let mut statement = Statement {
        opening_balance: 500,
        closing_balance: 600,
        lines: vec![line(2, -200), line(1, 300)],
    };
    let expected = [
        0xa1, 0x43, 0x30, 0x94, 0xa3, 0xbb, 0x3e, 0x34, 0xa0, 0x63, 0xc4, 0x0e, 0xce, 0x30, 0x5a,
        0x92, 0x76, 0xf8, 0x61, 0x9d, 0x89, 0x1b, 0x55, 0x82, 0xcf, 0x2f, 0x8d, 0xe3, 0x64, 0x64,
        0xbf, 0xdf,
    ];

    assert_eq!(
        statement_digest("bank-a", "KRW", &controls, &statement),
        expected
    );
    statement.lines[0].request_id.push('x');
    assert_ne!(
        statement_digest("bank-a", "KRW", &controls, &statement),
        expected
    );
}

#[tokio::test]
async fn the_bank_numbers_a_statement_again_only_when_its_content_changed() {
    let books = Books::start().await;
    let day = books.day(3).await;
    let paid = books.paid_on(day, 300).await;

    let (_, first) = issued(&books, day).await;
    let (_, again) = issued(&books, day).await;
    assert_eq!((first.sequence, &first), (1, &again));
    assert_eq!(listed(&books, day, day).await[0].sequence, 1);

    bank(&books).correct_booking(&paid, Some(310)).await;
    let issues = listed(&books, day, day + Days::days(1)).await;
    let (statement, corrected) = issued(&books, day).await;
    assert_eq!(issues.len(), 2);
    assert_eq!(issues[0].sequence, 2);
    assert_eq!(corrected.sequence, 2);
    assert_ne!(corrected.document, first.document);
    assert_eq!(issues[0].document, corrected.document);
    assert_eq!(issues[0].closing_balance, statement.closing_balance);
    assert_eq!(
        issues[0].digest,
        statement_digest(BANK, "KRW", &corrected, &statement)
    );

    bank(&books).correct_booking(&paid, Some(300)).await;
    let (_, back) = issued(&books, day).await;
    assert_eq!(back.sequence, 3);
}

#[tokio::test]
async fn the_bank_lists_a_closed_day_nobody_asked_for_and_leaves_out_one_it_holds() {
    let books = Books::start().await;
    let day = books.day(3).await;
    hold(&books, day + Days::days(1)).await;

    let days: Vec<Date> = listed(&books, day, books.today().await)
        .await
        .iter()
        .map(|issue| issue.day)
        .collect();

    assert_eq!(days, [day, day + Days::days(2)]);
    assert_eq!(
        count(&books, "SELECT count(*) FROM bank_statement").await,
        0
    );
}

#[tokio::test]
async fn two_instances_asking_for_the_same_day_at_once_get_one_sequence() {
    let books = Books::start().await;
    let day = books.day(3).await;
    let paid = books.paid_on(day, 300).await;
    let waits = books.postgres.database_that_waits_for_locks().await;
    let mut held = books.database.begin().await.unwrap();
    sqlx::query("LOCK TABLE pretend_bank_statement_issue IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();

    let asked: Vec<_> = (0..4)
        .map(|_| {
            let bank = PretendBank::new(waits.clone(), crate::support::business_zone());
            tokio::spawn(async move { bank.statement(COMPANY_BANK_ACCOUNT_NUMBER, day).await })
        })
        .collect();
    waits_for_a_lock(&books, 4).await;
    held.commit().await.unwrap();
    let mut documents = Vec::new();
    for answer in asked {
        let StatementAnswer::Issued(_, controls) = answer.await.unwrap() else {
            panic!("an instance got no statement");
        };
        documents.push((controls.sequence, controls.document));
    }
    documents.dedup();
    assert_eq!(documents.len(), 1);
    assert_eq!(documents[0].0, 1);

    let mut held = books.database.begin().await.unwrap();
    sqlx::query("LOCK TABLE pretend_bank_statement_issue IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let waiting = PretendBank::new(waits, crate::support::business_zone());
    let late =
        tokio::spawn(async move { waiting.statement(COMPANY_BANK_ACCOUNT_NUMBER, day).await });
    waits_for_a_lock(&books, 1).await;
    bank(&books).correct_booking(&paid, Some(310)).await;
    held.commit().await.unwrap();
    let StatementAnswer::Issued(statement, controls) = late.await.unwrap() else {
        panic!("the late instance got no statement");
    };
    assert_eq!((controls.sequence, statement.closing_balance), (2, -310));
}

async fn waits_for_a_lock(books: &Books, sessions: i64) {
    tokio::time::timeout(Duration::from_secs(15), async {
        while count(
            books,
            "SELECT count(*) FROM pg_stat_activity \
             WHERE wait_event_type = 'Lock' AND query LIKE 'LOCK TABLE pretend_bank%'",
        )
        .await
            < sessions
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn the_list_of_the_bank_is_kept_once_a_day_and_names_the_statement_in_force() {
    let books = Books::start().await;
    let scripted = Scripted::on(&books);
    let day = books.day(1).await;
    books.paid_on(day, 300).await;
    books.received_on(day, 500).await;
    assert!(read_issues(&books, day, day).await.is_empty());

    scripted.passes(&books).await;
    scripted.passes(&books).await;

    assert_eq!(scripted.asked().0, 1);
    let issues = read_issues(&books, day - Days::days(5), books.today().await).await;
    let (status, statement) = books.get(&in_force(day)).await;
    assert_eq!(status, StatusCode::OK, "{statement}");
    assert_eq!(issues.len(), 1);
    let digest = &listed(&books, day, day).await[0].digest;
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(
        issues[0],
        json!({
            "day": day.to_string(),
            "document": statement["document"],
            "sequence": 1,
            "digest": hex,
            "closingBalance": 200,
            "listedAt": issues[0]["listedAt"],
        })
    );
    assert!(issues[0]["listedAt"].is_string());
    assert_eq!(
        statement,
        json!({
            "account": COMPANY_BANK_ACCOUNT_NUMBER,
            "day": day.to_string(),
            "revision": 1,
            "document": statement["document"],
            "sequence": 1,
            "openingBalance": 0,
            "closingBalance": 200,
            "controlCredits": "500",
            "controlDebits": "300",
            "lineCount": 2,
        })
    );
}

#[tokio::test]
async fn an_unchanged_list_is_read_again_the_next_day_and_only_then_says_a_new_time() {
    let books = Books::start().await;
    let day = books.day(1).await;
    books.reconciliation.reconcile_due_days().await.unwrap();
    books.sql(LISTED_A_DAY_AGO).await;
    let before = read_issues(&books, day, day).await;

    books.reconciliation.reconcile_due_days().await.unwrap();

    let after = read_issues(&books, day, day).await;
    assert_ne!(before[0]["listedAt"], after[0]["listedAt"]);
    assert_eq!(before[0]["document"], after[0]["document"]);
    assert_eq!(
        count(&books, "SELECT count(*) FROM bank_statement_issue").await,
        1
    );
}

#[tokio::test]
async fn a_statement_that_comes_after_the_list_of_the_day_makes_the_list_read_again() {
    let books = Books::start().await;
    let scripted = Scripted::on(&books);
    let day = books.day(1).await;
    hold(&books, day).await;
    scripted.passes(&books).await;
    scripted.passes(&books).await;
    assert!(read_issues(&books, day, day).await.is_empty());
    assert_eq!(scripted.asked().0, 1);

    books.sql("DELETE FROM pretend_bank_statement_hold").await;
    scripted.passes(&books).await;

    let (_, statement) = books.get(&in_force(day)).await;
    let issues = read_issues(&books, day, day).await;
    assert_eq!(issues[0]["document"], statement["document"]);
}

#[tokio::test]
async fn a_correction_the_list_names_first_is_asked_for_without_waiting_for_the_next_day() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    books.reconciliation.reconcile_due_days().await.unwrap();
    bank(&books).correct_booking(&paid, Some(310)).await;
    books.reconciliation.reconcile_due_days().await.unwrap();
    assert_eq!(books.get(&in_force(day)).await.1["sequence"], 1);
    books.sql(LISTED_A_DAY_AGO).await;
    books.reconciliation.reconcile_due_days().await.unwrap();
    assert_eq!(read_issues(&books, day, day).await[0]["sequence"], 2);

    books.reconciliation.reconcile_due_days().await.unwrap();
    books.reconciliation.reconcile_due_days().await.unwrap();

    let (_, statement) = books.get(&in_force(day)).await;
    assert_eq!(statement["sequence"], 2);
    assert_eq!(statement["closingBalance"], -310);
    assert_eq!(books.run_of(day).await["rechecks"], 1);
}

#[tokio::test]
async fn a_kept_statement_older_than_the_days_checked_again_is_listed_by_itself() {
    let books = Books::start().await;
    let scripted = Scripted::on(&books);
    let day = books.day(1).await;
    let long_ago = books.day(20).await;
    books.paid_on(long_ago, 100).await;
    books.reconcile(long_ago).await;

    scripted.passes(&books).await;
    scripted.passes(&books).await;

    let days: Vec<Value> = read_issues(&books, long_ago, day)
        .await
        .iter()
        .map(|issue| issue["day"].clone())
        .collect();
    assert_eq!(days, [json!(long_ago.to_string()), json!(day.to_string())]);
    assert_eq!(scripted.asked().0, 2);
}

#[derive(Clone)]
struct Scripted {
    bank: Arc<PretendBank>,
    list: Arc<Mutex<Option<Vec<StatementIssue>>>>,
    statement: Arc<Mutex<Option<(Statement, StatementControls)>>>,
    lists_asked: Arc<Mutex<Vec<(Date, Date)>>>,
    statements_asked: Arc<Mutex<Vec<Date>>>,
    pause: Option<Arc<Pause>>,
    recheck_days: u32,
    silent: bool,
}

#[derive(Default)]
struct Pause {
    read: Notify,
    resume: Notify,
}

impl Pause {
    async fn read(&self) {
        tokio::time::timeout(Duration::from_secs(30), self.read.notified())
            .await
            .expect("the bank is asked");
    }

    async fn resumed(&self) {
        tokio::time::timeout(Duration::from_secs(60), self.resume.notified())
            .await
            .expect("the answer of the bank goes on");
    }
}

impl Scripted {
    fn on(books: &Books) -> Self {
        Self {
            bank: Arc::new(bank(books)),
            list: Arc::default(),
            statement: Arc::default(),
            lists_asked: Arc::default(),
            statements_asked: Arc::default(),
            pause: None,
            recheck_days: banking_service::STATEMENT_RECHECK_DAYS_UNSET,
            silent: false,
        }
    }

    fn paused(&self, pause: &Arc<Pause>) -> Self {
        Self {
            pause: Some(pause.clone()),
            ..self.clone()
        }
    }

    fn without_rechecks(self) -> Self {
        Self {
            recheck_days: 0,
            ..self
        }
    }

    fn silent(&self) -> Self {
        Self {
            silent: true,
            ..self.clone()
        }
    }

    fn lists(&self, issues: Option<Vec<StatementIssue>>) {
        *self.list.lock().unwrap() = issues;
    }

    fn answers(&self, statement: Option<(Statement, StatementControls)>) {
        *self.statement.lock().unwrap() = statement;
    }

    fn asked(&self) -> (usize, usize) {
        (
            self.lists_asked.lock().unwrap().len(),
            self.statements_asked.lock().unwrap().len(),
        )
    }

    fn reconciliation(&self, books: &Books) -> super::web::Reconciliation<Self> {
        banking_service::reconciliation(
            books.database.clone(),
            self.clone(),
            crate::support::business_zone(),
            Time::MIDNIGHT,
            self.recheck_days,
            &books.metrics,
        )
    }

    async fn passes(&self, books: &Books) {
        self.reconciliation(books)
            .reconcile_due_days()
            .await
            .unwrap();
    }

    async fn wait(&self) {
        if let Some(pause) = &self.pause {
            pause.read.notify_one();
            pause.resumed().await;
        }
    }
}

impl Statements for Scripted {
    async fn statement(&self, account: &str, day: Date) -> StatementAnswer {
        self.statements_asked.lock().unwrap().push(day);
        let scripted = self.statement.lock().unwrap().clone();
        let answer = match scripted {
            Some((statement, controls)) if controls.day == day => {
                StatementAnswer::Issued(statement, controls)
            }
            _ => self.bank.statement(account, day).await,
        };
        self.wait().await;
        answer
    }

    async fn issues(&self, account: &str, from: Date, to: Date) -> Option<Vec<StatementIssue>> {
        self.lists_asked.lock().unwrap().push((from, to));
        if self.silent {
            self.wait().await;
            return None;
        }
        let scripted = self.list.lock().unwrap().clone();
        let answer = match scripted {
            Some(issues) => Some(issues),
            None => self.bank.issues(account, from, to).await,
        };
        self.wait().await;
        answer
    }
}

type Seen = (Date, String, String, Option<i32>, i32, i32, bool);

impl Books {
    async fn disagreements(&self) -> Vec<Seen> {
        sqlx::query_as(
            "SELECT day, said_by, kind, said_sequence, held_sequence, times_seen, resolved_at IS NOT NULL \
             FROM bank_statement_disagreement ORDER BY disagreement_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn open_disagreements(&self) -> String {
        self.reconciliation.reconcile_due_days().await.unwrap();
        self.gauge("jaypay_bank_statement_disagreements_open")
            .rsplit(' ')
            .next()
            .unwrap()
            .to_owned()
    }

    async fn told(&self, day: Date) -> Vec<(String, String)> {
        let (_, body) = self.get(&format!("{ISSUES}?from={day}&to={day}")).await;
        body["disagreements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|told| {
                assert_eq!(told["day"], day.to_string());
                assert!(told["firstSeenAt"].is_string());
                let text = |name: &str| told[name].as_str().unwrap().to_owned();
                (text("saidBy"), text("kind"))
            })
            .collect()
    }
}

fn seen(
    day: Date,
    by: &str,
    kind: &str,
    said: Option<i32>,
    held: i32,
    times: i32,
    resolved: bool,
) -> Seen {
    (
        day,
        by.to_owned(),
        kind.to_owned(),
        said,
        held,
        times,
        resolved,
    )
}

fn told(by: &str, kind: &str) -> Vec<(String, String)> {
    vec![(by.to_owned(), kind.to_owned())]
}

#[tokio::test]
async fn a_list_that_takes_back_what_the_bank_listed_is_recorded_once_and_resolved_by_a_right_one()
{
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    let first = listed(&books, day, day).await;
    bank(&books).correct_booking(&paid, Some(310)).await;
    let scripted = Scripted::on(&books);
    scripted.passes(&books).await;
    let current = listed(&books, day, day).await;
    let mut changed = current.clone();
    changed[0].digest[0] ^= 1;
    books.sql(LISTED_A_DAY_AGO).await;
    let kept = read_issues(&books, day, day).await;

    scripted.lists(Some(vec![]));
    for _ in 0..3 {
        scripted.passes(&books).await;
    }
    assert_eq!(scripted.asked().0, 2);
    scripted.lists(Some(first));
    minutes_pass(&books, 60).await;
    scripted.passes(&books).await;
    scripted.lists(Some(changed));
    minutes_pass(&books, 60).await;
    let ((), log) = super::support::logged(scripted.passes(&books)).await;

    assert!(log.text().contains("LIST_TAKES_BACK"), "{}", log.text());
    assert_eq!(
        books.disagreements().await,
        [
            seen(day, "LIST", "LIST_TAKES_BACK", None, 2, 1, true),
            seen(day, "LIST", "LIST_TAKES_BACK", Some(1), 2, 1, true),
            seen(day, "LIST", "LIST_TAKES_BACK", Some(2), 2, 1, false),
        ]
    );
    assert!(read_issues(&books, day, day).await.is_empty());
    assert_eq!(books.told(day).await, told("LIST", "LIST_TAKES_BACK"));
    assert_eq!(books.open_disagreements().await, "1");

    scripted.lists(Some(current));
    minutes_pass(&books, 60).await;
    scripted.passes(&books).await;
    assert!(books.disagreements().await[2].6);
    let resolutions: Vec<String> = sqlx::query_scalar(
        "SELECT resolution FROM bank_statement_disagreement ORDER BY disagreement_id",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(resolutions, ["SAID_OTHERWISE", "SAID_OTHERWISE", "AGREES"]);
    let since: i64 = count(
        &books,
        "SELECT count(DISTINCT disagreeing_since - first_seen_at) FROM bank_statement_disagreement",
    )
    .await;
    assert_eq!(since, 3);
    assert_ne!(read_issues(&books, day, day).await, kept);
    assert!(books.told(day).await.is_empty());
    assert_eq!(books.open_disagreements().await, "0");
}

#[tokio::test]
async fn a_list_that_does_not_know_our_statement_is_asked_for_again_by_the_hour_and_not_each_minute()
 {
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    let first = listed(&books, day, day).await;
    bank(&books).correct_booking(&paid, Some(310)).await;
    let scripted = Scripted::on(&books);
    for (answer, said) in [(vec![], None), (first, Some(1))] {
        scripted.lists(Some(answer));
        books.sql("DELETE FROM bank_statement_disagreement").await;
        books.sql("DELETE FROM bank_statement_listed_day").await;
        let before = scripted.asked().0;
        for _ in 0..3 {
            scripted.passes(&books).await;
        }
        assert_eq!(scripted.asked().0, before + 1);
        assert_eq!(
            books.disagreements().await,
            [seen(
                day,
                "LIST",
                "LIST_WITHOUT_OUR_STATEMENT",
                said,
                2,
                1,
                false
            )]
        );
        assert_eq!(
            count(&books, "SELECT count(*) FROM bank_statement_issue").await,
            0
        );
        assert_eq!(
            books.told(day).await,
            told("LIST", "LIST_WITHOUT_OUR_STATEMENT")
        );
    }
}

#[tokio::test]
async fn one_day_that_disagrees_leaves_the_other_days_listed_and_is_asked_for_alone() {
    let books = Books::start().await;
    let (day, next) = (books.day(2).await, books.day(1).await);
    let scripted = Scripted::on(&books);
    books
        .sql(&format!(
            "INSERT INTO bank_statement_schedule (first_day) VALUES ('{day}')"
        ))
        .await;
    scripted.lists(Some(listed(&books, next, next).await));
    scripted.passes(&books).await;
    assert_eq!(read_issues(&books, day, next).await.len(), 1);
    assert_eq!(books.disagreements().await.len(), 1);

    scripted.lists(None);
    minutes_pass(&books, 60).await;
    scripted.passes(&books).await;

    assert_eq!(
        *scripted.lists_asked.lock().unwrap(),
        [(day, next), (day, day)]
    );
    assert_eq!(read_issues(&books, day, next).await.len(), 2);
    assert!(books.disagreements().await[0].6);
}

#[tokio::test]
async fn a_statement_older_than_the_list_spends_no_check_and_is_asked_for_again_by_the_hour() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    let scripted = Scripted::on(&books);
    scripted.passes(&books).await;
    scripted.answers(Some(issued(&books, day).await));
    bank(&books).correct_booking(&paid, Some(310)).await;
    books.sql(LISTED_A_DAY_AGO).await;
    books.reconciled_a_day_ago(day).await;
    let checked = |run: &Value| (run["rechecks"].clone(), run["lastRecheckedAt"].clone());
    scripted.passes(&books).await;
    let run = checked(&books.run_of(day).await);
    let before = scripted.asked().1;

    let (one, other) = (Arc::new(Pause::default()), Arc::new(Pause::default()));
    let (first, second) = (scripted.paused(&one), scripted.paused(&other));
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(first.passes(&books), second.passes(&books), async {
            one.read().await;
            other.read().await;
            one.resume.notify_one();
            other.resume.notify_one();
        })
    })
    .await
    .expect("both instances ask the bank");
    for _ in 0..3 {
        scripted.passes(&books).await;
    }

    assert_eq!(scripted.asked().1, before + 2);
    assert_eq!(
        books.disagreements().await,
        [seen(
            day,
            "STATEMENT",
            "STATEMENT_IS_OLDER",
            Some(1),
            2,
            1,
            false
        )]
    );
    assert_eq!(checked(&books.run_of(day).await), run);
    assert_eq!(
        books.told(day).await,
        told("STATEMENT", "STATEMENT_IS_OLDER")
    );

    minutes_pass(&books, 60).await;
    let ((), log) = super::support::logged(scripted.passes(&books)).await;
    assert!(!log.text().contains("STATEMENT_IS_OLDER"), "{}", log.text());
    assert_eq!(books.disagreements().await[0].5, 2);
    scripted.answers(None);
    minutes_pass(&books, 60).await;
    scripted.passes(&books).await;
    assert!(books.disagreements().await[0].6);
    assert_eq!(books.get(&in_force(day)).await.1["sequence"], 2);
}

#[tokio::test]
async fn a_first_statement_the_list_contradicts_still_answers_the_balance_and_gives_way_to_the_right_one()
 {
    let books = Books::start().await;
    let (day, next) = (books.day(2).await, books.day(1).await);
    let paid = books.paid_on(day, 300).await;
    let scripted = Scripted::on(&books);
    let old = issued(&books, day).await;
    let mut other_content = issued(&books, day).await;
    other_content.0.lines[0].request_id.push('x');
    bank(&books).correct_booking(&paid, Some(310)).await;
    let right = listed(&books, day, next).await;
    other_content.1.sequence = right[0].sequence;
    other_content.1.document = right[0].document.clone();

    for (answer, kind, said) in [
        (old, "STATEMENT_IS_OLDER", 1),
        (other_content, "ONE_ISSUE_TWO_CONTENTS", 2),
    ] {
        books
            .sql("TRUNCATE bank_statement, bank_statement_line, bank_statement_run, bank_statement_difference, bank_statement_difference_change, bank_statement_issue, bank_statement_listed_day, bank_statement_disagreement, bank_statement_schedule")
            .await;
        books
            .sql(&format!(
                "INSERT INTO bank_statement_schedule (first_day) VALUES ('{day}')"
            ))
            .await;
        hold(&books, day).await;
        scripted.lists(Some(right.clone()));
        scripted.answers(None);
        scripted.passes(&books).await;
        scripted.lists(None);
        scripted.answers(Some(answer));
        scripted.passes(&books).await;

        for (at, closing) in [(day, -300), (next, -310)] {
            let (_, balance) = books
                .balance(&format!("?after={}", at - Days::days(1)))
                .await;
            assert_eq!(balance["state"], "RECONCILED", "{balance}");
            assert_eq!(balance["closingBalance"], closing);
        }
        assert_eq!(books.told(day).await, told("STATEMENT", kind));
        assert!(read_issues(&books, day, day).await.is_empty());

        books.sql("DELETE FROM pretend_bank_statement_hold").await;
        scripted.answers(None);
        minutes_pass(&books, 60).await;
        scripted.passes(&books).await;
        assert_eq!(
            books.disagreements().await,
            [seen(day, "STATEMENT", kind, Some(said), 2, 1, true)]
        );
        assert_eq!(books.run_of(day).await["revision"], 2);
        let (_, balance) = books
            .balance(&format!("?after={}", day - Days::days(1)))
            .await;
        assert_eq!(balance["closingBalance"], -310);
        assert_eq!(read_issues(&books, day, day).await.len(), 1);
    }
}

#[tokio::test]
async fn one_issue_with_two_contents_is_recorded_and_never_a_new_revision() {
    let books = Books::start().await;
    let day = books.day(1).await;
    books.paid_on(day, 300).await;
    let scripted = Scripted::on(&books);
    scripted.passes(&books).await;
    let right = issued(&books, day).await;
    let mut wrong = right.clone();
    wrong.0.lines[0].request_id = "another-request".to_owned();
    scripted.answers(Some(wrong));
    books.reconciled_a_day_ago(day).await;
    let differences = books.differences().await;
    for _ in 0..2 {
        scripted.passes(&books).await;
    }

    assert_eq!(
        books.disagreements().await,
        [seen(
            day,
            "STATEMENT",
            "ONE_ISSUE_TWO_CONTENTS",
            Some(1),
            1,
            1,
            false
        )]
    );
    assert_eq!(
        count(&books, "SELECT count(*) FROM bank_statement").await,
        1
    );
    assert_eq!(books.differences().await, differences);

    scripted.answers(None);
    minutes_pass(&books, 60).await;
    scripted.passes(&books).await;
    assert!(books.disagreements().await[0].6);
    assert_eq!(books.run_of(day).await["rechecks"], 1);
}

#[tokio::test]
async fn an_answer_read_before_another_instance_stored_a_newer_one_is_no_disagreement() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    let scripted = Scripted::on(&books);
    scripted.passes(&books).await;
    books.sql(LISTED_A_DAY_AGO).await;
    let pause = Arc::new(Pause::default());
    let late = scripted.paused(&pause);
    tokio::join!(late.passes(&books), async {
        pause.read().await;
        bank(&books).correct_booking(&paid, Some(310)).await;
        scripted.passes(&books).await;
        assert_eq!(read_issues(&books, day, day).await[0]["sequence"], 2);
        pause.resume.notify_one();
    });
    assert!(books.disagreements().await.is_empty());
    assert_eq!(read_issues(&books, day, day).await[0]["sequence"], 2);

    scripted.passes(&books).await;
    books.sql(LISTED_A_DAY_AGO).await;
    books.reconciled_a_day_ago(day).await;
    let pause = Arc::new(Pause::default());
    let late = scripted.paused(&pause);
    tokio::join!(late.passes(&books), async {
        pause.read().await;
        bank(&books).correct_booking(&paid, Some(320)).await;
        let other = Scripted::on(&books);
        other.lists(Some(listed(&books, day, day).await));
        hold(&books, day).await;
        other.passes(&books).await;
        assert_eq!(read_issues(&books, day, day).await[0]["sequence"], 3);
        pause.resume.notify_one();
    });
    assert!(books.disagreements().await.is_empty());
}

#[tokio::test]
async fn the_time_of_a_list_is_when_the_bank_was_asked() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let pause = Arc::new(Pause::default());
    let scripted = Scripted::on(&books);
    books.reconcile(day).await;
    let slow = scripted.paused(&pause);
    let (_, answered_at) = tokio::join!(slow.passes(&books), async {
        pause.read().await;
        let at: String = sqlx::query_scalar(
            "SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US')",
        )
        .fetch_one(books.database.pool())
        .await
        .unwrap();
        pause.resume.notify_one();
        at
    });
    let listed_at = read_issues(&books, day, day).await[0]["listedAt"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(listed_at < answered_at, "{listed_at} {answered_at}");
}

#[tokio::test]
async fn the_pages_of_the_lines_make_the_statement_until_another_revision_is_in_force() {
    let books = Books::start().await;
    let day = books.day(3).await;
    let first = books.paid_on(day, 10).await;
    for amount in [20, 30, 40, 50] {
        books.paid_on(day, amount).await;
    }
    books.reconcile(day).await;
    let (_, head) = books.get(&in_force(day)).await;
    let revision = head["revision"].clone();
    let page = |after: Option<&str>| {
        let after = after
            .map(|after| format!("&after={after}"))
            .unwrap_or_default();
        format!("{}/lines?revision={revision}&size=2{after}", in_force(day))
    };

    let mut lines = Vec::new();
    let mut sizes = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let (status, body) = books.get(&page(after.as_deref())).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let read = body["lines"].as_array().unwrap().clone();
        sizes.push(read.len());
        lines.extend(read);
        match body["nextAfter"].as_str() {
            Some(next) => after = Some(next.to_owned()),
            None => break,
        }
    }
    assert_eq!(sizes, [2, 2, 1]);
    let whole = books.revisions(day).await["revisions"][0]["lines"].clone();
    assert_eq!(json!(lines), whole);

    bank(&books).correct_booking(&first, Some(11)).await;
    books.reconciled_a_day_ago(day).await;
    books.reconciliation.reconcile_due_days().await.unwrap();
    let (status, replaced) = books.get(&page(Some("1"))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(replaced["error"], "STATEMENT_REPLACED");
}

impl Books {
    async fn kept_again_by_the_release_before(&self, day: Date) {
        self.sql(&format!(
            "INSERT INTO bank_statement (day, revision, account, opening_balance, closing_balance, line_count) \
             SELECT day, revision + 1, account, opening_balance, closing_balance, line_count \
             FROM bank_statement_in_force WHERE day = '{day}'"
        ))
        .await;
        self.sql(&format!(
            "INSERT INTO bank_statement_line (day, revision, transaction_number, request_id, amount, booked_at) \
             SELECT day, revision + 1, transaction_number, request_id, amount, booked_at \
             FROM bank_statement_line WHERE day = '{day}' AND revision = 1"
        ))
        .await;
        self.sql(&format!(
            "UPDATE bank_statement_run SET revision = 2 WHERE day = '{day}'"
        ))
        .await;
        self.reconciled_a_day_ago(day).await;
    }
}

#[tokio::test]
async fn a_statement_kept_without_a_document_gets_one_without_a_word_on_the_differences() {
    let books = Books::start().await;
    let day = books.day(3).await;
    let unknown = books.only_the_bank_booked(day, 400).await;
    let matched = books.paid_on(day, 300).await;
    for reconciled in [day, day + Days::days(1), day + Days::days(2)] {
        books.reconcile(reconciled).await;
    }
    books.kept_again_by_the_release_before(day).await;
    let (status, refused) = books.get(&in_force(day)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(refused["error"], "STATEMENT_NOT_FOUND");
    books
        .sql(&format!(
            "UPDATE bank_transfer SET amount = 301 WHERE request_id = '{matched}'"
        ))
        .await;
    sqlx::query(
        "INSERT INTO bank_transfer (request_id, to_bank_account_number, amount, status, requested_at) \
         SELECT request_id, to_account, amount, 'SUCCEEDED', received_at \
         FROM pretend_bank_received_transfer WHERE request_id = $1",
    )
    .bind(&unknown)
    .execute(books.database.pool())
    .await
    .unwrap();
    let differences = books.differences().await;
    let changes = books.changes().await;
    let run = books.run_of(day).await;
    assert_eq!(differences.len(), 1);

    books.reconciliation.reconcile_due_days().await.unwrap();

    let (status, statement) = books.get(&in_force(day)).await;
    assert_eq!(status, StatusCode::OK, "{statement}");
    assert_eq!(
        books.revisions(day).await["revisions"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let after = books.run_of(day).await;
    assert_eq!(
        (&after["revision"], &after["rechecks"]),
        (&json!(3), &json!(1))
    );
    for kept in ["outcome", "matched", "differences", "reconciledAt"] {
        assert_eq!(after[kept], run[kept], "{kept}");
    }
    assert_eq!(books.differences().await, differences);
    assert_eq!(books.changes().await, changes);

    books
        .sql(&format!(
            "UPDATE bank_transfer SET amount = 300 WHERE request_id = '{matched}'"
        ))
        .await;
    books.reconcile(day + Days::days(1)).await;
    assert_eq!(
        books.changes().await[1..],
        [super::change(&unknown, "MATCHED_LATER", "SYSTEM"),]
    );
}

#[tokio::test]
async fn the_reads_of_the_statement_refuse_what_they_cannot_read() {
    let books = Books::start().await;
    let day = books.day(3).await;
    let lines = format!("{}/lines", in_force(day));
    for (path, status, error) in [
        (ISSUES.to_owned(), 400, "INVALID_DAY"),
        (format!("{ISSUES}?from={day}"), 400, "INVALID_DAY"),
        (format!("{ISSUES}?from={day}&to=today"), 400, "INVALID_DAY"),
        (
            format!("{ISSUES}?from={day}&to={day}&to={day}"),
            400,
            "INVALID_DAY",
        ),
        (
            format!("{ISSUES}?from={day}&to={}", day - Days::days(1)),
            400,
            "INVALID_DAY",
        ),
        (
            "/banking/statement-reconciliation/statements/today/in-force".to_owned(),
            400,
            "INVALID_DAY",
        ),
        (in_force(day), 404, "STATEMENT_NOT_FOUND"),
        (lines.clone(), 400, "INVALID_REVISION"),
        (format!("{lines}?revision=a"), 400, "INVALID_REVISION"),
        (format!("{lines}?revision=0"), 400, "INVALID_REVISION"),
        (
            format!("{lines}?revision=1&revision=1"),
            400,
            "INVALID_REVISION",
        ),
        (
            format!("{lines}?revision=1&size=0"),
            400,
            "INVALID_QUEUE_PAGE",
        ),
        (format!("{lines}?revision=1"), 404, "STATEMENT_NOT_FOUND"),
    ] {
        let (answered, body) = books.get(&path).await;
        assert_eq!(answered.as_u16(), status, "{path} {body}");
        assert_eq!(body["error"], error, "{path}");
    }
}

#[tokio::test]
async fn a_list_read_before_another_instance_received_a_newer_statement_is_no_disagreement() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    let scripted = Scripted::on(&books);
    scripted.passes(&books).await;
    books.sql(LISTED_A_DAY_AGO).await;
    let pause = Arc::new(Pause::default());
    let late = scripted.paused(&pause);
    tokio::join!(late.passes(&books), async {
        pause.read().await;
        bank(&books).correct_booking(&paid, Some(310)).await;
        books.reconciled_a_day_ago(day).await;
        let other = Scripted::on(&books);
        let twice = [
            listed(&books, day, day).await,
            listed(&books, day, day).await,
        ]
        .concat();
        other.lists(Some(twice));
        other.passes(&books).await;
        assert_eq!(books.get(&in_force(day)).await.1["sequence"], 2);
        pause.resume.notify_one();
    });
    assert!(books.disagreements().await.is_empty());
}

#[tokio::test]
async fn a_list_that_names_a_day_twice_is_not_read() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let scripted = Scripted::on(&books);
    let once = listed(&books, day, day).await;
    scripted.lists(Some([once.clone(), once].concat()));
    scripted.passes(&books).await;
    assert_eq!(scripted.asked().0, 1);
    assert!(read_issues(&books, day, day).await.is_empty());
    assert!(books.disagreements().await.is_empty());
}

#[tokio::test]
async fn a_right_statement_does_not_resolve_what_the_list_said() {
    let books = Books::start().await;
    let day = books.day(1).await;
    books.paid_on(day, 300).await;
    let scripted = Scripted::on(&books);
    scripted.passes(&books).await;
    scripted.lists(Some(vec![]));
    books.sql(LISTED_A_DAY_AGO).await;
    scripted.passes(&books).await;
    books.reconciled_a_day_ago(day).await;
    scripted.passes(&books).await;
    assert_eq!(books.run_of(day).await["rechecks"], 1);
    assert_eq!(books.told(day).await, told("LIST", "LIST_TAKES_BACK"));
}

#[tokio::test]
async fn a_person_whose_answer_came_late_gets_the_run_of_the_kept_statement() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    let pause = Arc::new(Pause::default());
    let late = Scripted::on(&books).paused(&pause).reconciliation(&books);
    let (run, ()) = tokio::join!(late.reconcile(day), async {
        pause.read().await;
        bank(&books).correct_booking(&paid, Some(310)).await;
        books.reconcile(day).await;
        pause.resume.notify_one();
    });
    assert!(run.unwrap().unwrap().reconciled_at.is_some());
    assert!(books.disagreements().await.is_empty());
    assert_eq!(books.get(&in_force(day)).await.1["sequence"], 2);
}

#[tokio::test]
async fn a_document_already_kept_for_another_day_is_not_taken_for_this_one() {
    let books = Books::start().await;
    let (day, next) = (books.day(2).await, books.day(1).await);
    books.reconcile(day).await;
    let mut answer = issued(&books, next).await;
    answer.1.document = issued(&books, day).await.1.document;
    let scripted = Scripted::on(&books);
    scripted.answers(Some(answer));
    bank(&books)
        .issues(COMPANY_BANK_ACCOUNT_NUMBER, day, next)
        .await
        .unwrap();
    let run = scripted.reconciliation(&books).reconcile(next).await;
    assert!(run.unwrap().unwrap().reconciled_at.is_some());
    assert_eq!(
        books.disagreements().await,
        [seen(
            next,
            "STATEMENT",
            "ONE_ISSUE_TWO_CONTENTS",
            Some(1),
            1,
            1,
            false
        )]
    );
    scripted.lists(Some(listed(&books, day, day).await));
    books
        .sql(&format!(
            "INSERT INTO bank_statement_schedule (first_day) VALUES ('{day}')"
        ))
        .await;
    scripted.passes(&books).await;
    assert_eq!(
        count(&books, "SELECT count(*) FROM bank_statement_issue").await,
        1
    );
    for named in [day, next] {
        assert!(read_issues(&books, named, named).await.is_empty());
        assert!(
            books
                .told(named)
                .await
                .contains(&told("STATEMENT", "ONE_ISSUE_TWO_CONTENTS")[0])
        );
    }
}

#[tokio::test]
async fn a_document_of_an_earlier_revision_is_not_taken_for_a_later_issue() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    let first = books.reconcile(day).await;
    let document = issued(&books, day).await.1.document;
    assert!(first.reconciled_at.is_some());
    let scripted = Scripted::on(&books);
    for amount in [310, 320] {
        bank(&books).correct_booking(&paid, Some(amount)).await;
        books.reconciled_a_day_ago(day).await;
        books.sql("DELETE FROM bank_statement_listed_day").await;
        if amount == 320 {
            books.sql("DELETE FROM bank_statement_issue").await;
            let mut answer = issued(&books, day).await;
            answer.1.document = document.clone();
            scripted.answers(Some(answer));
        }
        scripted.passes(&books).await;
    }
    assert_eq!(books.run_of(day).await["revision"], 2);
    assert_eq!(
        books.disagreements().await,
        [seen(
            day,
            "STATEMENT",
            "ONE_ISSUE_TWO_CONTENTS",
            Some(3),
            1,
            1,
            false
        )]
    );
}

async fn tries_were(books: &Books, minutes: i64) {
    books
        .sql(&format!(
            "UPDATE bank_statement_list_unanswered SET \
               tried_at = tried_at - interval '{minutes} minutes', \
               unanswered_since = unanswered_since - interval '{minutes} minutes'"
        ))
        .await;
    books
        .sql(&format!(
            "UPDATE bank_statement_run SET last_tried_at = last_tried_at - interval '{minutes} minutes'"
        ))
        .await;
}

async fn minutes_pass(books: &Books, minutes: i64) {
    tries_were(books, minutes).await;
    books
        .sql(&format!(
            "UPDATE bank_statement_disagreement SET \
               disagreeing_since = disagreeing_since - interval '{minutes} minutes', \
               first_seen_at = first_seen_at - interval '{minutes} minutes', \
               last_seen_at = last_seen_at - interval '{minutes} minutes'"
        ))
        .await;
}

#[tokio::test]
async fn a_bank_that_puts_it_right_after_a_minute_is_heard_within_minutes() {
    let books = Books::start().await;
    let day = books.day(1).await;
    books.paid_on(day, 300).await;
    let scripted = Scripted::on(&books);
    scripted.passes(&books).await;
    let mut wrong = issued(&books, day).await;
    wrong.0.lines[0].request_id.push('x');
    scripted.answers(Some(wrong));
    scripted.lists(Some(vec![]));
    books.reconciled_a_day_ago(day).await;
    books.sql(LISTED_A_DAY_AGO).await;
    scripted.passes(&books).await;
    assert_eq!(books.disagreements().await.len(), 2);

    scripted.answers(None);
    scripted.lists(None);
    minutes_pass(&books, 2).await;
    scripted.passes(&books).await;

    assert!(books.disagreements().await.iter().all(|seen| seen.6));
}

#[tokio::test]
async fn the_wait_for_a_bank_that_stays_wrong_grows_and_stops_at_an_hour() {
    let books = Books::start().await;
    let day = books.day(1).await;
    books.paid_on(day, 300).await;
    let scripted = Scripted::on(&books);
    scripted.passes(&books).await;
    let mut wrong = issued(&books, day).await;
    wrong.0.lines[0].request_id.push('x');
    scripted.answers(Some(wrong));
    scripted.lists(Some(vec![]));
    books.reconciled_a_day_ago(day).await;
    books.sql(LISTED_A_DAY_AGO).await;
    scripted.passes(&books).await;
    for (disagreed_for, wait) in [(0, 1), (1, 2), (10, 11), (58, 59), (59, 60), (600, 60)] {
        for (waited, asked) in [(wait * 60 - 30, 0), (wait * 60 + 1, 1)] {
            books
                .sql(&format!(
                    "UPDATE bank_statement_disagreement SET \
                       last_seen_at = now() - interval '{waited} seconds', \
                       disagreeing_since = now() - interval '{waited} seconds' - interval '{disagreed_for} minutes'"
                ))
                .await;
            tries_were(&books, 60 * 24).await;
            let before = scripted.asked();
            scripted.passes(&books).await;
            assert_eq!(
                scripted.asked(),
                (before.0 + asked, before.1 + asked),
                "{disagreed_for} {waited}"
            );
        }
    }
    assert_eq!(books.disagreements().await.len(), 2);
}

#[tokio::test]
async fn a_right_answer_asked_for_before_a_disagreement_is_asked_for_again_and_then_resolves_it() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    let scripted = Scripted::on(&books);
    scripted.passes(&books).await;
    let mut wrong = issued(&books, day).await;
    wrong.0.lines[0].request_id.push('x');
    bank(&books).correct_booking(&paid, Some(310)).await;
    books.reconciled_a_day_ago(day).await;
    let pause = Arc::new(Pause::default());
    let late = scripted.paused(&pause);
    tokio::join!(late.passes(&books), async {
        pause.read().await;
        let other = Scripted::on(&books);
        other.answers(Some(wrong));
        other.passes(&books).await;
        pause.resume.notify_one();
    });
    assert_eq!(books.told(day).await.len(), 1);
    assert_eq!(books.run_of(day).await["revision"], 1);

    minutes_pass(&books, 2).await;
    scripted.passes(&books).await;
    assert!(books.disagreements().await[0].6);
    assert_eq!(books.run_of(day).await["revision"], 2);
}

#[tokio::test]
async fn every_other_wrong_answer_of_the_list_is_a_row_of_its_own_and_the_same_one_is_not() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    bank(&books).correct_booking(&paid, Some(310)).await;
    listed(&books, day, day).await;
    bank(&books).correct_booking(&paid, Some(320)).await;
    let scripted = Scripted::on(&books);
    scripted.passes(&books).await;
    let mut wrong = listed(&books, day, day).await;
    wrong[0].digest[0] ^= 1;
    books.sql(LISTED_A_DAY_AGO).await;
    let changes: [fn(&mut StatementIssue); 5] = [
        |_| (),
        |issue| issue.digest[1] ^= 1,
        |issue| issue.closing_balance += 1,
        |issue| issue.document.push('x'),
        |issue| issue.sequence -= 1,
    ];
    for (rows, change) in (1..).zip(changes) {
        change(&mut wrong[0]);
        scripted.lists(Some(wrong.clone()));
        for _ in 0..2 {
            scripted.passes(&books).await;
            minutes_pass(&books, 60).await;
        }
        let seen = books.disagreements().await;
        assert_eq!(seen.len(), rows);
        assert_eq!(seen[rows - 1].5, 2);
        assert_eq!(seen.iter().filter(|seen| !seen.6).count(), 1);
    }
}

#[tokio::test]
async fn a_first_statement_asked_for_before_a_newer_list_is_kept_without_a_disagreement() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    let scripted = Scripted::on(&books);
    let pause = Arc::new(Pause::default());
    let late = scripted.paused(&pause).reconciliation(&books);
    let (run, ()) = tokio::join!(late.reconcile(day), async {
        pause.read().await;
        bank(&books).correct_booking(&paid, Some(310)).await;
        let other = Scripted::on(&books);
        other.lists(Some(listed(&books, day, day).await));
        hold(&books, day).await;
        other.passes(&books).await;
        assert_eq!(read_issues(&books, day, day).await[0]["sequence"], 2);
        pause.resume.notify_one();
    });
    assert!(run.unwrap().unwrap().reconciled_at.is_some());
    assert!(books.disagreements().await.is_empty());

    books.sql("DELETE FROM pretend_bank_statement_hold").await;
    tries_were(&books, 2).await;
    scripted.passes(&books).await;
    assert_eq!(books.get(&in_force(day)).await.1["sequence"], 2);
}

#[tokio::test]
async fn a_correction_listed_for_a_day_no_longer_watched_is_still_asked_for() {
    let books = Books::start().await;
    let day = books.day(20).await;
    let paid = books.paid_on(day, 300).await;
    books.reconcile(day).await;
    bank(&books).correct_booking(&paid, Some(310)).await;
    let scripted = Scripted::on(&books);
    scripted.passes(&books).await;
    assert_eq!(read_issues(&books, day, day).await[0]["sequence"], 2);
    assert_eq!(books.get(&in_force(day)).await.1["sequence"], 1);

    scripted.passes(&books).await;
    let asked = scripted.asked();
    scripted.passes(&books).await;

    assert_eq!(scripted.asked(), asked);
    assert_eq!(books.get(&in_force(day)).await.1["sequence"], 2);
    assert_eq!(books.run_of(day).await["rechecks"], 1);
}

#[tokio::test]
async fn statements_the_bank_lists_but_does_not_give_are_asked_for_ever_less_often() {
    let books = Books::start().await;
    let scripted = Scripted::on(&books);
    let mut days = Vec::new();
    for ago in 20..28 {
        let day = books.day(ago).await;
        let paid = books.paid_on(day, 300).await;
        books.reconcile(day).await;
        bank(&books).correct_booking(&paid, Some(310)).await;
        days.push(day);
    }
    scripted.passes(&books).await;
    for day in &days {
        hold(&books, *day).await;
    }
    let before = scripted.asked().1;
    for _ in 0..3 {
        scripted.passes(&books).await;
    }
    assert_eq!(scripted.asked().1, before + days.len());

    for (tried_for, wait) in [(0, 1), (10, 11), (600, 60)] {
        for (waited, asked) in [(wait * 60 - 30, 0), (wait * 60 + 1, days.len())] {
            books
                .sql(&format!(
                    "UPDATE bank_statement_issue SET \
                       first_listed_at = now() - interval '{waited} seconds' - interval '{tried_for} minutes'"
                ))
                .await;
            books
                .sql(&format!(
                    "UPDATE bank_statement_run SET last_tried_at = now() - interval '{waited} seconds'"
                ))
                .await;
            let before = scripted.asked().1;
            scripted.passes(&books).await;
            assert_eq!(scripted.asked().1, before + asked, "{tried_for} {waited}");
        }
    }
    let run = books.run_of(days[0]).await;
    assert_eq!((&run["rechecks"], &run["revision"]), (&json!(0), &json!(1)));
}

#[tokio::test]
async fn a_disagreement_the_bank_stops_answering_about_is_asked_for_ever_less_often() {
    let books = Books::start().await;
    let day = books.day(1).await;
    books.paid_on(day, 300).await;
    let scripted = Scripted::on(&books);
    scripted.passes(&books).await;
    let mut wrong = issued(&books, day).await;
    wrong.0.lines[0].request_id.push('x');
    scripted.answers(Some(wrong));
    books.reconciled_a_day_ago(day).await;
    scripted.passes(&books).await;
    scripted.answers(None);
    hold(&books, day).await;
    minutes_pass(&books, 10).await;
    let before = scripted.asked().1;
    for _ in 0..3 {
        scripted.passes(&books).await;
    }
    assert_eq!(scripted.asked().1, before + 1);
}

#[tokio::test]
async fn pages_of_two_contents_under_one_document_are_never_put_together() {
    let books = Books::start().await;
    let day = books.day(1).await;
    for amount in [10, 20, 30] {
        books.paid_on(day, amount).await;
    }
    let scripted = Scripted::on(&books);
    let right = listed(&books, day, day).await;
    let mut wrong = issued(&books, day).await;
    wrong.0.lines[2].request_id.push('x');
    hold(&books, day).await;
    scripted.lists(Some(right));
    scripted.passes(&books).await;
    scripted.answers(Some(wrong));
    scripted.passes(&books).await;
    let (_, head) = books.get(&in_force(day)).await;
    let page = |after: &str| {
        let revision = &head["revision"];
        format!("{}/lines?revision={revision}&size=2{after}", in_force(day))
    };
    let (status, first) = books.get(&page("")).await;
    assert_eq!(status, StatusCode::OK, "{first}");

    books.sql("DELETE FROM pretend_bank_statement_hold").await;
    scripted.answers(None);
    minutes_pass(&books, 60).await;
    scripted.passes(&books).await;

    let (_, now) = books.get(&in_force(day)).await;
    assert_eq!(
        (&now["document"], &now["sequence"]),
        (&head["document"], &head["sequence"])
    );
    let after = format!("&after={}", first["nextAfter"].as_str().unwrap());
    let (status, replaced) = books.get(&page(&after)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{replaced}");
    assert_eq!(replaced["error"], "STATEMENT_REPLACED");
}

#[tokio::test]
async fn a_first_statement_that_differs_from_a_list_stored_while_it_was_asked_for_is_not_left_alone()
 {
    let books = Books::start().await;
    let day = books.day(1).await;
    books.paid_on(day, 300).await;
    let scripted = Scripted::on(&books).without_rechecks();
    let right = listed(&books, day, day).await;
    let mut wrong = issued(&books, day).await;
    wrong.0.lines[0].request_id.push('x');
    scripted.answers(Some(wrong));
    let pause = Arc::new(Pause::default());
    let late = scripted.paused(&pause);
    tokio::join!(late.passes(&books), async {
        pause.read().await;
        hold(&books, day).await;
        let other = Scripted::on(&books).without_rechecks();
        other.lists(Some(right));
        other.passes(&books).await;
        books.sql("DELETE FROM pretend_bank_statement_hold").await;
        pause.resume.notify_one();
    });
    assert_eq!(books.get(&in_force(day)).await.1["sequence"], 1);
    assert!(books.disagreements().await.is_empty());

    minutes_pass(&books, 2).await;
    let before = scripted.asked().1;
    for _ in 0..3 {
        scripted.passes(&books).await;
    }
    assert_eq!(scripted.asked().1, before + 1);
    assert_eq!(
        books.told(day).await,
        told("STATEMENT", "ONE_ISSUE_TWO_CONTENTS")
    );

    scripted.answers(None);
    minutes_pass(&books, 2).await;
    for _ in 0..3 {
        scripted.passes(&books).await;
        minutes_pass(&books, 60).await;
    }
    assert_eq!(scripted.asked().1, before + 2);
    assert!(books.told(day).await.is_empty());
    assert_eq!(books.run_of(day).await["revision"], 2);
}

#[tokio::test]
async fn only_a_listed_issue_that_is_not_the_one_in_force_is_asked_for_again() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    let first = listed(&books, day, day).await;
    bank(&books).correct_booking(&paid, Some(310)).await;
    let scripted = Scripted::on(&books).without_rechecks();
    scripted.passes(&books).await;
    minutes_pass(&books, 2).await;
    books
        .sql(&format!(
            "INSERT INTO bank_statement_issue (account, day, sequence, document, digest, closing_balance) \
             VALUES ('{COMPANY_BANK_ACCOUNT_NUMBER}', '{day}', 1, '{}', sha256('of the first'), 1)",
            first[0].document
        ))
        .await;
    let before = scripted.asked().1;
    scripted.passes(&books).await;
    assert_eq!(scripted.asked().1, before);

    for (column, other) in [
        ("document", "document || 'x'"),
        ("digest", "sha256(digest)"),
        ("closing_balance", "closing_balance + 1"),
    ] {
        books
            .sql(&format!(
                "CREATE TABLE before_{column} AS SELECT * FROM bank_statement_issue"
            ))
            .await;
        books
            .sql(&format!(
                "UPDATE bank_statement_issue SET {column} = {other} WHERE sequence = 2"
            ))
            .await;
        tries_were(&books, 60).await;
        let before = scripted.asked().1;
        scripted.passes(&books).await;
        assert_eq!(scripted.asked().1, before + 1, "{column}");
        books
            .sql(&format!(
                "UPDATE bank_statement_issue issue SET {column} = kept.{column} \
                 FROM before_{column} kept WHERE kept.sequence = issue.sequence"
            ))
            .await;
        books.sql("DELETE FROM bank_statement_disagreement").await;
    }
}

#[tokio::test]
async fn a_statement_kept_without_a_document_is_asked_for_once_when_the_list_names_it() {
    let books = Books::start().await;
    let day = books.day(1).await;
    books.paid_on(day, 300).await;
    books.reconcile(day).await;
    books.kept_again_by_the_release_before(day).await;
    let scripted = Scripted::on(&books).without_rechecks();
    for _ in 0..4 {
        scripted.passes(&books).await;
        minutes_pass(&books, 60).await;
    }
    assert_eq!(scripted.asked().1, 1);
    assert_eq!(books.get(&in_force(day)).await.1["revision"], 3);
}

#[tokio::test]
async fn a_list_the_bank_does_not_give_is_asked_for_ever_less_often() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let scripted = Scripted::on(&books);
    let twice = [
        listed(&books, day, day).await,
        listed(&books, day, day).await,
    ]
    .concat();
    let silent = scripted.silent();
    silent.passes(&books).await;
    for (unanswered_for, wait) in [(0, 1), (10, 11), (59, 60), (600, 60)] {
        for unreadable in [false, true] {
            for (waited, asked) in [(wait * 60 - 30, 0), (wait * 60 + 1, 1)] {
                books
                    .sql(&format!(
                        "UPDATE bank_statement_list_unanswered SET \
                           tried_at = now() - interval '{waited} seconds', \
                           unanswered_since = now() - interval '{waited} seconds' - interval '{unanswered_for} minutes'"
                    ))
                    .await;
                let before = scripted.asked().0;
                scripted.lists(unreadable.then(|| twice.clone()));
                let bank = if unreadable { &scripted } else { &silent };
                bank.passes(&books).await;
                assert_eq!(
                    scripted.asked().0,
                    before + asked,
                    "{unanswered_for} {waited} {unreadable}"
                );
            }
        }
    }

    scripted.lists(None);
    tries_were(&books, 60).await;
    scripted.passes(&books).await;
    assert_eq!(read_issues(&books, day, day).await.len(), 1);
    assert_eq!(
        count(
            &books,
            "SELECT count(*) FROM bank_statement_list_unanswered"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn a_disagreement_of_the_list_the_bank_stops_listing_is_asked_for_ever_less_often() {
    let books = Books::start().await;
    let day = books.day(20).await;
    books.paid_on(day, 300).await;
    books.reconcile(day).await;
    let scripted = Scripted::on(&books);
    scripted.lists(Some(
        listed(&books, books.day(1).await, books.day(1).await).await,
    ));
    scripted.passes(&books).await;
    scripted.lists(Some(vec![]));
    tries_were(&books, 2).await;
    scripted.passes(&books).await;
    assert_eq!(books.told(day).await.len(), 1);

    minutes_pass(&books, 10).await;
    let before = scripted.asked().0;
    for _ in 0..3 {
        scripted.silent().passes(&books).await;
    }
    assert_eq!(scripted.asked().0, before + 1);
    minutes_pass(&books, 9).await;
    scripted.silent().passes(&books).await;
    assert_eq!(scripted.asked().0, before + 1);
    minutes_pass(&books, 3).await;
    scripted.lists(None);
    scripted.passes(&books).await;
    assert!(books.told(day).await.is_empty());
}

#[tokio::test]
async fn a_list_that_was_not_answered_does_not_hide_one_another_instance_read_meanwhile() {
    let books = Books::start().await;
    let scripted = Scripted::on(&books);
    scripted.silent().passes(&books).await;
    minutes_pass(&books, 2).await;
    let pause = Arc::new(Pause::default());
    let mut late = scripted.paused(&pause);
    late.silent = true;
    tokio::join!(late.passes(&books), async {
        pause.read().await;
        scripted.passes(&books).await;
        pause.resume.notify_one();
    });
    assert_eq!(
        count(
            &books,
            "SELECT count(*) FROM bank_statement_list_unanswered"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn the_wait_for_a_list_counts_from_the_first_try_the_bank_did_not_answer() {
    let books = Books::start().await;
    let scripted = Scripted::on(&books);
    let silent = scripted.silent();
    silent.passes(&books).await;
    tries_were(&books, 10).await;
    silent.passes(&books).await;
    assert_eq!(scripted.asked().0, 2);
    tries_were(&books, 5).await;
    silent.passes(&books).await;
    assert_eq!(scripted.asked().0, 2);
    tries_were(&books, 7).await;
    silent.passes(&books).await;
    assert_eq!(scripted.asked().0, 3);
}

#[tokio::test]
async fn watched_days_whose_statements_came_after_the_list_are_listed_with_one_question() {
    let books = Books::start().await;
    let (day, next) = (books.day(2).await, books.day(1).await);
    books
        .sql(&format!(
            "INSERT INTO bank_statement_schedule (first_day) VALUES ('{day}')"
        ))
        .await;
    let scripted = Scripted::on(&books);
    hold(&books, day).await;
    hold(&books, next).await;
    scripted.passes(&books).await;
    books.sql("DELETE FROM pretend_bank_statement_hold").await;
    scripted.passes(&books).await;

    assert_eq!(
        *scripted.lists_asked.lock().unwrap(),
        [(day, next), (day, next)]
    );
    assert_eq!(read_issues(&books, day, next).await.len(), 2);
}
