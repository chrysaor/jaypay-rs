use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use banking_service::{
    adapter::bank::{ISSUER, statement_digest},
    domain::{Statement, StatementControls, StatementIssue, StatementLine},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use time::{Date, Duration as Days, Month, Time};

use super::{
    BUSINESS_DAY_ZONE, Books, COMPANY_BANK_ACCOUNT_NUMBER, Metrics, PretendBank, StatementAnswer,
    Statements,
};

const ISSUES: &str = "/banking/statement-reconciliation/issues";

fn bank(books: &Books) -> PretendBank {
    PretendBank::new(books.database.clone())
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
        statement_digest(ISSUER, "KRW", &corrected, &statement)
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
    let mut held = books.database.begin().await.unwrap();
    sqlx::query("LOCK TABLE pretend_bank_statement_issue IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();

    let asked: Vec<_> = (0..4)
        .map(|_| {
            let bank = bank(&books);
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
    let waiting = bank(&books);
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
    let day = books.day(1).await;
    books.paid_on(day, 300).await;
    books.received_on(day, 500).await;
    assert!(read_issues(&books, day, day).await.is_empty());

    books.reconciliation.reconcile_due_days().await.unwrap();
    books.reconciliation.reconcile_due_days().await.unwrap();

    assert_eq!(
        count(&books, "SELECT count(*) FROM bank_statement_issue_list").await,
        1
    );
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
    books
        .sql("UPDATE bank_statement_issue_list SET listed_at = listed_at - interval '1 day'")
        .await;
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
    let day = books.day(1).await;
    hold(&books, day).await;
    books.reconciliation.reconcile_due_days().await.unwrap();
    books.reconciliation.reconcile_due_days().await.unwrap();
    assert!(read_issues(&books, day, day).await.is_empty());
    assert_eq!(
        count(&books, "SELECT count(*) FROM bank_statement_issue_list").await,
        1
    );

    books.sql("DELETE FROM pretend_bank_statement_hold").await;
    books.reconciliation.reconcile_due_days().await.unwrap();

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
    books
        .sql("UPDATE bank_statement_issue_list SET listed_at = listed_at - interval '1 day'")
        .await;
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
    let day = books.day(1).await;
    let long_ago = books.day(20).await;
    books.paid_on(long_ago, 100).await;
    books.reconcile(long_ago).await;

    books.reconciliation.reconcile_due_days().await.unwrap();
    books.reconciliation.reconcile_due_days().await.unwrap();

    let days: Vec<Value> = read_issues(&books, long_ago, day)
        .await
        .iter()
        .map(|issue| issue["day"].clone())
        .collect();
    assert_eq!(days, [json!(long_ago.to_string()), json!(day.to_string())]);
    assert_eq!(
        count(&books, "SELECT count(*) FROM bank_statement_issue_list").await,
        2
    );
}

struct ListingBank {
    bank: PretendBank,
    list: Arc<Mutex<Option<Vec<StatementIssue>>>>,
}

impl Statements for ListingBank {
    async fn statement(&self, account: &str, day: Date) -> StatementAnswer {
        self.bank.statement(account, day).await
    }

    async fn issues(&self, _: &str, _: Date, _: Date) -> Option<Vec<StatementIssue>> {
        self.list.lock().unwrap().clone()
    }
}

#[tokio::test]
async fn a_list_that_takes_back_what_the_bank_listed_is_not_kept() {
    let books = Books::start().await;
    let day = books.day(1).await;
    let paid = books.paid_on(day, 300).await;
    let first = listed(&books, day, day).await;
    bank(&books).correct_booking(&paid, Some(310)).await;
    books.reconciliation.reconcile_due_days().await.unwrap();
    let kept = read_issues(&books, day, day).await;
    assert_eq!(kept[0]["sequence"], 2);
    let current = listed(&books, day, day).await;
    let list = Arc::new(Mutex::new(None));
    let other = banking_service::reconciliation(
        books.database.clone(),
        ListingBank {
            bank: bank(&books),
            list: list.clone(),
        },
        BUSINESS_DAY_ZONE,
        Time::MIDNIGHT,
        banking_service::STATEMENT_RECHECK_DAYS_UNSET,
        &Metrics::default(),
    );
    books
        .sql("UPDATE bank_statement_issue_list SET listed_at = listed_at - interval '1 day'")
        .await;
    let kept = {
        let aged = read_issues(&books, day, day).await;
        assert_ne!(aged, kept);
        aged
    };
    let changed = |change: fn(&mut StatementIssue)| {
        let mut issues = current.clone();
        change(&mut issues[0]);
        Some(issues)
    };

    for answer in [
        None,
        Some(vec![]),
        Some(first.clone()),
        changed(|issue| issue.digest[0] ^= 1),
        changed(|issue| issue.closing_balance += 1),
        changed(|issue| issue.sequence += 1),
        changed(|issue| {
            issue.sequence += 1;
            issue.document = " ".to_owned();
        }),
        changed(|issue| issue.day = issue.day.previous_day().unwrap()),
        Some([current.clone(), current.clone()].concat()),
    ] {
        *list.lock().unwrap() = answer.clone();
        other.reconcile_due_days().await.unwrap();
        assert_eq!(read_issues(&books, day, day).await, kept, "{answer:?}");
    }
    assert_eq!(
        count(&books, "SELECT count(*) FROM bank_statement_issue").await,
        1
    );
    *list.lock().unwrap() = Some(current);
    other.reconcile_due_days().await.unwrap();
    assert_ne!(read_issues(&books, day, day).await, kept);
}

#[tokio::test]
async fn an_older_issue_of_the_bank_does_not_replace_the_one_in_force() {
    let books = Books::start().await;
    let day = books.day(3).await;
    let paid = books.paid_on(day, 300).await;
    let (old, old_controls) = issued(&books, day).await;
    bank(&books).correct_booking(&paid, Some(310)).await;
    books.reconcile(day).await;
    let (_, kept) = books.get(&in_force(day)).await;
    assert_eq!(kept["sequence"], 2);
    let differences = books.differences().await;
    books.reconciled_a_day_ago(day).await;

    struct OldAnswer(PretendBank, Date, Statement, StatementControls);
    impl Statements for OldAnswer {
        async fn statement(&self, account: &str, day: Date) -> StatementAnswer {
            if day == self.1 {
                StatementAnswer::Issued(self.2.clone(), self.3.clone())
            } else {
                self.0.statement(account, day).await
            }
        }

        async fn issues(&self, account: &str, from: Date, to: Date) -> Option<Vec<StatementIssue>> {
            self.0.issues(account, from, to).await
        }
    }
    banking_service::reconciliation(
        books.database.clone(),
        OldAnswer(bank(&books), day, old, old_controls),
        BUSINESS_DAY_ZONE,
        Time::MIDNIGHT,
        banking_service::STATEMENT_RECHECK_DAYS_UNSET,
        &Metrics::default(),
    )
    .reconcile_due_days()
    .await
    .unwrap();

    assert_eq!(books.get(&in_force(day)).await.1, kept);
    assert_eq!(books.differences().await, differences);
}

#[tokio::test]
async fn the_pages_of_the_lines_make_the_statement_until_another_document_is_in_force() {
    let books = Books::start().await;
    let day = books.day(3).await;
    let first = books.paid_on(day, 10).await;
    for amount in [20, 30, 40, 50] {
        books.paid_on(day, amount).await;
    }
    books.reconcile(day).await;
    let (_, head) = books.get(&in_force(day)).await;
    let document = head["document"].as_str().unwrap().to_owned();
    let page = |after: Option<&str>| {
        let after = after
            .map(|after| format!("&after={after}"))
            .unwrap_or_default();
        format!("{}/lines?document={document}&size=2{after}", in_force(day))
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
        (lines.clone(), 400, "INVALID_DOCUMENT"),
        (
            format!("{lines}?document=a&document=b"),
            400,
            "INVALID_DOCUMENT",
        ),
        (
            format!("{lines}?document=a&size=0"),
            400,
            "INVALID_QUEUE_PAGE",
        ),
        (format!("{lines}?document=a"), 404, "STATEMENT_NOT_FOUND"),
    ] {
        let (answered, body) = books.get(&path).await;
        assert_eq!(answered.as_u16(), status, "{path} {body}");
        assert_eq!(body["error"], error, "{path}");
    }
}
