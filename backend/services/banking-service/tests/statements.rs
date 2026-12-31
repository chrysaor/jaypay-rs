#[path = "statements/controls.rs"]
mod controls;
#[path = "statements/issues.rs"]
mod issues;
#[path = "statements/order.rs"]
mod order;
#[path = "statements/restart.rs"]
mod restart;
mod support;

use std::sync::Arc;

use banking_service::{
    adapter::{bank::PretendBank, web},
    application::{ReconcileFailed, StatementAnswer, Statements},
    company_account,
    domain::{RunOutcome, StatementRun},
};
use jaypay_business_zone::BusinessZone;
use jaypay_common::{database::Database, http_client::Url, metrics::Metrics};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    COMPANY_BANK_ACCOUNT_NUMBER, Members, Postgres, TEST_TIMEOUT, business_zone, clock::Clock,
    named_client, new_request_id, serve,
};
use time::{Date, Duration as Days, OffsetDateTime, Time};

const STAFF: &str = "operator-kim";

type Reconciliation = web::Reconciliation<PretendBank>;

struct Books {
    zone: BusinessZone,
    database: Database,
    banking: banking_service::Banking,
    reconciliation: Arc<Reconciliation>,
    service: String,
    metrics: Metrics,
    client: reqwest::Client,
    postgres: Postgres,
}

impl Books {
    async fn start() -> Self {
        let zone = business_zone();
        let today = zone.day_of(OffsetDateTime::now_utc()).unwrap();
        Self::start_in(zone, today, Time::from_hms(12, 0, 0).unwrap())
            .await
            .0
    }

    async fn start_in(zone: BusinessZone, day: Date, at: Time) -> (Self, Clock) {
        let postgres = Postgres::start().await;
        let clock = Clock::showing(&postgres.database().await, zone.clone(), day, at).await;
        let database = postgres.database().await;
        database.migrate(postgres.migrations()).await.unwrap();
        let metrics = Metrics::default();
        let members = Members::new();
        let banking = banking_service::banking(
            database.clone(),
            members.start().await,
            PretendBank::new(database.clone(), zone.clone()),
            metrics.clone(),
            TEST_TIMEOUT,
            Url::parse("http://127.0.0.1:9").unwrap(),
        )
        .unwrap();
        let reconciliation = Arc::new(Self::reconciliation_on(&database, &zone, &metrics));
        let service = format!(
            "http://{}",
            serve(web::statement_routes(reconciliation.clone())).await
        );
        let books = Self {
            zone,
            database,
            banking,
            reconciliation,
            service,
            metrics,
            client: named_client(),
            postgres,
        };
        (books, clock)
    }

    fn reconciliation_on(
        database: &Database,
        zone: &BusinessZone,
        metrics: &Metrics,
    ) -> Reconciliation {
        banking_service::reconciliation(
            database.clone(),
            PretendBank::new(database.clone(), zone.clone()),
            zone.clone(),
            Time::MIDNIGHT,
            banking_service::STATEMENT_RECHECK_DAYS_UNSET,
            metrics,
        )
    }

    async fn today(&self) -> Date {
        sqlx::query_scalar("SELECT (now() AT TIME ZONE $1)::date")
            .bind(self.zone.name())
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn day(&self, days_ago: i64) -> Date {
        self.today().await - Days::days(days_ago)
    }

    async fn execute(&self, sql: &'static str, request_id: &str, day: Date, at: &str) {
        sqlx::query(sql)
            .bind(request_id)
            .bind(day)
            .bind(at)
            .bind(self.zone.name())
            .execute(self.database.pool())
            .await
            .unwrap();
    }

    async fn requested_on(&self, request_id: &str, day: Date, at: &str) {
        self.execute(
            "UPDATE bank_transfer SET requested_at = ($2::timestamp + $3::interval) AT TIME ZONE $4 \
             WHERE request_id = $1",
            request_id,
            day,
            at,
        )
        .await;
    }

    async fn booked_on(&self, request_id: &str, day: Date, at: &str) {
        self.execute(
            "UPDATE pretend_bank_received_transfer \
             SET received_at = ($2::timestamp + $3::interval) AT TIME ZONE $4 WHERE request_id = $1",
            request_id,
            day,
            at,
        )
        .await;
    }

    async fn paid_on(&self, day: Date, amount: i64) -> String {
        let request_id = new_request_id();
        let recorded = self
            .banking
            .transfer(&company_account().send(
                &request_id,
                Some("KB".to_owned()),
                Some("100-1".to_owned()),
                amount,
            ))
            .await
            .unwrap();
        assert_eq!(recorded.status().name(), "SUCCEEDED");
        self.requested_on(&request_id, day, "12 hours").await;
        self.booked_on(&request_id, day, "12 hours").await;
        request_id
    }

    async fn received_on(&self, day: Date, amount: i64) -> String {
        let request_id = new_request_id();
        self.banking
            .transfer(&company_account().receive(
                &request_id,
                Some("KB".to_owned()),
                Some("200-1".to_owned()),
                amount,
            ))
            .await
            .unwrap();
        self.requested_on(&request_id, day, "9 hours").await;
        self.booked_on(&request_id, day, "9 hours").await;
        request_id
    }

    async fn only_the_bank_booked(&self, day: Date, amount: i64) -> String {
        let request_id = new_request_id();
        sqlx::query(
            "INSERT INTO pretend_bank_received_transfer \
             (request_id, bank_decision, money_moved, amount, from_account, to_account, received_at) \
             VALUES ($1, 'ACCEPTED', true, $2, '300-1', $3, ($4::timestamp + interval '10 hours') AT TIME ZONE $5)",
        )
        .bind(&request_id)
        .bind(amount)
        .bind(COMPANY_BANK_ACCOUNT_NUMBER)
        .bind(day)
        .bind(self.zone.name())
        .execute(self.database.pool())
        .await
        .unwrap();
        request_id
    }

    async fn sql(&self, sql: &str) {
        sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(self.database.pool())
            .await
            .unwrap();
    }

    async fn reconcile(&self, day: Date) -> StatementRun {
        self.reconciliation.reconcile(day).await.unwrap().unwrap()
    }

    async fn differences(&self) -> Vec<(String, String, String, Option<i64>, Option<i64>)> {
        sqlx::query_as(
            "SELECT request_id, kind, state, our_amount, bank_amount FROM bank_statement_difference \
             ORDER BY difference_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn changes(&self) -> Vec<(String, String, String)> {
        sqlx::query_as(
            "SELECT d.request_id, c.action, c.changed_by FROM bank_statement_difference_change c \
             JOIN bank_statement_difference d USING (difference_id) ORDER BY c.change_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    fn gauge(&self, name: &str) -> String {
        self.metrics
            .encode()
            .lines()
            .find(|line| line.starts_with(name) && !line.starts_with('#'))
            .unwrap_or_default()
            .to_owned()
    }

    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let response = self
            .client
            .post(format!("{}{path}", self.service))
            .header("x-jaypay-staff", STAFF)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        let response = self
            .client
            .get(format!("{}{path}", self.service))
            .header("x-jaypay-staff", STAFF)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }
}

fn difference(
    request_id: &str,
    kind: &str,
    state: &str,
    ours: Option<i64>,
    bank: Option<i64>,
) -> (String, String, String, Option<i64>, Option<i64>) {
    (
        request_id.to_owned(),
        kind.to_owned(),
        state.to_owned(),
        ours,
        bank,
    )
}

fn change(request_id: &str, action: &str, by: &str) -> (String, String, String) {
    (request_id.to_owned(), action.to_owned(), by.to_owned())
}

#[tokio::test]
async fn the_pretend_bank_issues_the_statement_of_a_closed_day_with_its_balances_and_holds_it_when_told()
 {
    let books = Books::start().await;
    let day = books.day(2).await;
    let before = books.received_on(day - Days::days(1), 1000).await;
    let paid = books.paid_on(day, 300).await;
    let received = books.received_on(day, 200).await;
    let bank = PretendBank::new(books.database.clone(), crate::support::business_zone());

    let StatementAnswer::Issued(statement, controls) =
        bank.statement(COMPANY_BANK_ACCOUNT_NUMBER, day).await
    else {
        panic!("the pretend bank issued no statement of a closed day");
    };

    assert_eq!(controls.account, COMPANY_BANK_ACCOUNT_NUMBER);
    assert_eq!(controls.day, day);
    assert_eq!(controls.line_count, 2);
    assert_eq!(controls.credits, 200);
    assert_eq!(controls.debits, 300);
    assert!(statement.verified_by(
        &controls,
        COMPANY_BANK_ACCOUNT_NUMBER,
        day,
        &crate::support::business_zone()
    ));
    assert_eq!(statement.opening_balance, 1000);
    assert_eq!(statement.closing_balance, 900);
    assert_eq!(
        statement
            .lines
            .iter()
            .map(|line| (line.request_id.as_str(), line.amount))
            .collect::<Vec<_>>(),
        [(received.as_str(), 200), (paid.as_str(), -300)]
    );
    assert!(statement.adds_up());
    assert_ne!(before, paid);
    assert_eq!(
        bank.statement(COMPANY_BANK_ACCOUNT_NUMBER, books.today().await)
            .await,
        StatementAnswer::NotIssued
    );
    books
        .sql(&format!(
            "INSERT INTO pretend_bank_statement_hold (account, day, until) \
             VALUES ('{COMPANY_BANK_ACCOUNT_NUMBER}', '{day}', now() + interval '1 hour')"
        ))
        .await;
    assert_eq!(
        bank.statement(COMPANY_BANK_ACCOUNT_NUMBER, day).await,
        StatementAnswer::NotIssued
    );
}

#[tokio::test]
async fn transfers_on_the_statement_of_their_day_match_and_leave_no_difference() {
    let books = Books::start().await;
    let day = books.day(2).await;
    books.paid_on(day, 500).await;
    books.received_on(day, 700).await;

    let run = books.reconcile(day).await;

    assert_eq!(run.outcome, RunOutcome::Matched);
    assert_eq!((run.matched, run.differences, run.attempts), (2, 0, 1));
    assert!(run.reconciled_at.is_some());
    assert_eq!(books.differences().await, []);
}

#[tokio::test]
async fn a_line_of_the_bank_without_a_transfer_that_moved_money_is_only_at_the_bank() {
    let books = Books::start().await;
    let day = books.day(2).await;
    let unknown = books.only_the_bank_booked(day, 400).await;
    let refused = books.paid_on(day, 600).await;
    books
        .sql(&format!(
            "UPDATE bank_transfer SET status = 'FAILED' WHERE request_id = '{refused}'"
        ))
        .await;

    let run = books.reconcile(day).await;

    assert_eq!(run.outcome, RunOutcome::DifferencesFound);
    assert_eq!(run.differences, 2);
    let mut found = books.differences().await;
    found.sort();
    let mut expected = vec![
        difference(&unknown, "ONLY_AT_THE_BANK", "OPEN", None, Some(400)),
        difference(&refused, "ONLY_AT_THE_BANK", "OPEN", Some(-600), Some(-600)),
    ];
    expected.sort();
    assert_eq!(found, expected);
}

#[tokio::test]
async fn a_paid_transfer_missing_from_the_statement_is_only_in_our_records_once_the_next_day_is_in()
{
    let books = Books::start().await;
    let day = books.day(3).await;
    let missing = books.paid_on(day, 500).await;
    books
        .sql(&format!(
            "DELETE FROM pretend_bank_received_transfer WHERE request_id = '{missing}'"
        ))
        .await;

    let first = books.reconcile(day).await;
    assert_eq!(first.outcome, RunOutcome::Matched);
    assert_eq!(books.differences().await, []);

    let next = books.reconcile(day + Days::days(1)).await;

    assert_eq!(next.outcome, RunOutcome::DifferencesFound);
    assert_eq!(
        books.differences().await,
        [difference(
            &missing,
            "ONLY_IN_OUR_RECORDS",
            "OPEN",
            Some(-500),
            None
        )]
    );
}

#[tokio::test]
async fn a_transfer_the_bank_books_after_midnight_matches_on_the_next_day_without_a_difference() {
    let books = Books::start().await;
    let day = books.day(3).await;
    let late = books.paid_on(day, 500).await;
    books.requested_on(&late, day, "23 hours 59 minutes").await;
    books
        .booked_on(&late, day + Days::days(1), "1 minute")
        .await;

    books.reconcile(day).await;
    let next = books.reconcile(day + Days::days(1)).await;

    assert_eq!(next.outcome, RunOutcome::Matched);
    assert_eq!(next.matched, 1);
    assert_eq!(books.differences().await, []);
}

#[tokio::test]
async fn a_difference_the_bank_later_answers_is_resolved_as_matched_later_and_kept() {
    let books = Books::start().await;
    let day = books.day(4).await;
    let slow = books.paid_on(day, 500).await;
    books.booked_on(&slow, day + Days::days(2), "8 hours").await;

    books.reconcile(day).await;
    books.reconcile(day + Days::days(1)).await;
    assert_eq!(
        books.differences().await,
        [difference(
            &slow,
            "ONLY_IN_OUR_RECORDS",
            "OPEN",
            Some(-500),
            None
        )]
    );

    let run = books.reconcile(day + Days::days(2)).await;

    assert_eq!(run.outcome, RunOutcome::Matched);
    assert_eq!(
        books.differences().await,
        [difference(
            &slow,
            "ONLY_IN_OUR_RECORDS",
            "RESOLVED",
            Some(-500),
            None
        )]
    );
    assert_eq!(
        books.changes().await,
        [
            change(&slow, "FOUND", "SYSTEM"),
            change(&slow, "MATCHED_LATER", "SYSTEM")
        ]
    );
}

#[tokio::test]
async fn an_amount_the_bank_booked_otherwise_differs_and_a_new_fact_supersedes_the_old_difference()
{
    let books = Books::start().await;
    let day = books.day(2).await;
    let paid = books.paid_on(day, 500).await;
    books
        .sql(&format!(
            "UPDATE pretend_bank_received_transfer SET amount = 450 WHERE request_id = '{paid}'"
        ))
        .await;

    books.reconcile(day).await;
    assert_eq!(
        books.differences().await,
        [difference(
            &paid,
            "AMOUNT_DIFFERS",
            "OPEN",
            Some(-500),
            Some(-450)
        )]
    );

    books
        .sql(&format!(
            "UPDATE bank_transfer SET status = 'FAILED' WHERE request_id = '{paid}'"
        ))
        .await;
    books.reconcile(day).await;

    assert_eq!(
        books.differences().await,
        [
            difference(&paid, "AMOUNT_DIFFERS", "RESOLVED", Some(-500), Some(-450)),
            difference(&paid, "ONLY_AT_THE_BANK", "OPEN", Some(-500), Some(-450)),
        ]
    );
    assert_eq!(
        books.changes().await,
        [
            change(&paid, "FOUND", "SYSTEM"),
            change(&paid, "SUPERSEDED", "SYSTEM"),
            change(&paid, "FOUND", "SYSTEM"),
        ]
    );
}

#[tokio::test]
async fn reconciling_a_day_again_keeps_one_run_and_one_difference() {
    let books = Books::start().await;
    let day = books.day(2).await;
    let unknown = books.only_the_bank_booked(day, 400).await;

    books.reconcile(day).await;
    let again = books.reconcile(day).await;

    assert_eq!(again.attempts, 2);
    assert_eq!(again.differences, 1);
    assert_eq!(
        books.differences().await,
        [difference(
            &unknown,
            "ONLY_AT_THE_BANK",
            "OPEN",
            None,
            Some(400)
        )]
    );
    assert_eq!(books.changes().await, [change(&unknown, "FOUND", "SYSTEM")]);
    let runs: i64 = sqlx::query_scalar("SELECT count(*) FROM bank_statement_run")
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    assert_eq!(runs, 1);
}

#[tokio::test]
async fn a_statement_the_bank_has_not_issued_leaves_the_day_not_reconciled_until_it_comes() {
    let books = Books::start().await;
    let day = books.day(2).await;
    books.paid_on(day, 500).await;
    books
        .sql(&format!(
            "INSERT INTO pretend_bank_statement_hold (account, day, until) \
             VALUES ('{COMPANY_BANK_ACCOUNT_NUMBER}', '{day}', NULL)"
        ))
        .await;

    let held = books.reconcile(day).await;

    assert_eq!(held.outcome, RunOutcome::StatementNotIssued);
    assert_eq!(held.reconciled_at, None);

    books.sql("DELETE FROM pretend_bank_statement_hold").await;
    let issued = books.reconcile(day).await;

    assert_eq!(issued.outcome, RunOutcome::Matched);
    assert_eq!((issued.attempts, issued.matched), (2, 1));
    assert_eq!(
        books.reconciliation.reconcile(books.today().await).await,
        Err(ReconcileFailed::DayNotClosed(books.day(1).await))
    );
}

#[tokio::test]
async fn a_day_closes_and_its_statement_is_issued_at_the_midnight_of_the_configured_zone() {
    for name in ["Asia/Tokyo", "America/New_York"] {
        let zone = BusinessZone::named(name).unwrap();
        let day = zone.day_of(OffsetDateTime::now_utc()).unwrap();
        let next = day.next_day().unwrap();
        let (books, clock) =
            Books::start_in(zone.clone(), day, Time::from_hms(23, 50, 0).unwrap()).await;
        let bank = PretendBank::new(books.database.clone(), zone);
        let early = books.received_on(day, 200).await;
        books
            .booked_on(&early, day, "23 hours 59 minutes 59 seconds")
            .await;
        let late = books.received_on(day, 300).await;
        books.booked_on(&late, next, "0 hours").await;

        assert_eq!(
            bank.statement(COMPANY_BANK_ACCOUNT_NUMBER, day).await,
            StatementAnswer::NotIssued,
            "{name}"
        );
        assert_eq!(
            books.reconciliation.reconcile(day).await,
            Err(ReconcileFailed::DayNotClosed(day.previous_day().unwrap())),
            "{name}"
        );

        clock.shows(next, Time::MIDNIGHT).await;

        let StatementAnswer::Issued(statement, controls) =
            bank.statement(COMPANY_BANK_ACCOUNT_NUMBER, day).await
        else {
            panic!("the statement of the day that ended was not issued in {name}");
        };
        let listed: Vec<&str> = statement
            .lines
            .iter()
            .map(|line| line.request_id.as_str())
            .collect();
        assert_eq!(listed, [early.as_str()], "{name}");
        assert!(
            statement.verified_by(&controls, COMPANY_BANK_ACCOUNT_NUMBER, day, &books.zone),
            "{name}"
        );
        assert!(books.reconciliation.reconcile(day).await.is_ok(), "{name}");
    }
}

#[tokio::test]
async fn the_schedule_catches_up_every_closed_day_once_and_tries_a_held_statement_again() {
    let books = Books::start().await;
    let first = books.day(4).await;
    books
        .sql(&format!(
            "INSERT INTO bank_statement_schedule (first_day) VALUES ('{first}')"
        ))
        .await;
    let unknown = books.only_the_bank_booked(books.day(3).await, 400).await;
    books
        .sql(&format!(
            "INSERT INTO pretend_bank_statement_hold (account, day, until) \
             VALUES ('{COMPANY_BANK_ACCOUNT_NUMBER}', '{}', NULL)",
            books.day(2).await
        ))
        .await;

    let runs = books.reconciliation.reconcile_due_days().await.unwrap();

    assert_eq!(
        runs.iter()
            .map(|run| (run.day, run.outcome))
            .collect::<Vec<_>>(),
        [
            (books.day(4).await, RunOutcome::Matched),
            (books.day(3).await, RunOutcome::DifferencesFound),
            (books.day(2).await, RunOutcome::StatementNotIssued),
            (books.day(1).await, RunOutcome::Matched),
        ]
    );
    assert_eq!(
        books.gauge("jaypay_bank_statement_days_not_reconciled"),
        "jaypay_bank_statement_days_not_reconciled 1"
    );
    assert_eq!(
        books.gauge("jaypay_bank_statement_differences_unresolved"),
        "jaypay_bank_statement_differences_unresolved 1"
    );

    books.sql("DELETE FROM pretend_bank_statement_hold").await;
    let again = books.reconciliation.reconcile_due_days().await.unwrap();

    assert_eq!(
        again
            .iter()
            .map(|run| (run.day, run.outcome))
            .collect::<Vec<_>>(),
        [(books.day(2).await, RunOutcome::Matched)]
    );
    assert_eq!(
        books.gauge("jaypay_bank_statement_days_not_reconciled"),
        "jaypay_bank_statement_days_not_reconciled 0"
    );
    assert_eq!(
        books.differences().await,
        [difference(
            &unknown,
            "ONLY_AT_THE_BANK",
            "OPEN",
            None,
            Some(400)
        )]
    );
    assert_eq!(books.reconciliation.reconcile_due_days().await.unwrap(), []);
}

#[tokio::test]
async fn two_instances_reconciling_at_once_run_each_day_once() {
    let books = Books::start().await;
    let first = books.day(3).await;
    books
        .sql(&format!(
            "INSERT INTO bank_statement_schedule (first_day) VALUES ('{first}')"
        ))
        .await;
    let unknown = books.only_the_bank_booked(books.day(2).await, 400).await;
    let other = Books::reconciliation_on(&books.database, &books.zone, &Metrics::default());

    for _ in 0..5 {
        let (one, two) = tokio::join!(
            books.reconciliation.reconcile_due_days(),
            other.reconcile_due_days()
        );
        if one.is_err() || two.is_err() {
            other.reconcile_due_days().await.unwrap();
        }
    }

    let attempts: Vec<i32> =
        sqlx::query_scalar("SELECT attempts FROM bank_statement_run ORDER BY day")
            .fetch_all(books.database.pool())
            .await
            .unwrap();
    assert_eq!(attempts, [1, 1, 1]);
    assert_eq!(books.changes().await, [change(&unknown, "FOUND", "SYSTEM")]);
}

#[tokio::test]
async fn a_person_investigates_and_resolves_a_difference_with_evidence_and_it_is_not_found_again() {
    let books = Books::start().await;
    let day = books.day(2).await;
    let unknown = books.only_the_bank_booked(day, 400).await;
    books.reconcile(day).await;

    let (listed, list) = books
        .get("/banking/statement-reconciliation/differences")
        .await;
    assert_eq!(listed, StatusCode::OK, "{list}");
    let id = list["differences"][0]["differenceId"].as_i64().unwrap();
    assert_eq!(list["differences"][0]["requestId"], json!(unknown));
    assert_eq!(list["differences"][0]["kind"], json!("ONLY_AT_THE_BANK"));
    assert_eq!(list["differences"][0]["bankAmount"], json!(400));
    let base = format!("/banking/statement-reconciliation/differences/{id}");

    let (investigated, answer) = books
        .post(
            &format!("{base}/investigate"),
            json!({"reasonCode": "OTHER", "reason": "Asked the bank who sent it"}),
        )
        .await;
    assert_eq!(investigated, StatusCode::OK, "{answer}");
    assert_eq!(answer["state"], json!("INVESTIGATING"));

    let (without_evidence, refused) = books
        .post(
            &format!("{base}/resolve"),
            json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank confirmed it"}),
        )
        .await;
    assert_eq!(without_evidence, StatusCode::BAD_REQUEST);
    assert_eq!(refused["error"], json!("EVIDENCE_REQUIRED"));

    let (resolved, answer) = books
        .post(
            &format!("{base}/resolve"),
            json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank confirmed it", "reference": "BANK-CASE-12"}),
        )
        .await;
    assert_eq!(resolved, StatusCode::OK, "{answer}");
    assert_eq!(answer["state"], json!("RESOLVED"));
    assert_eq!(answer["resolution"], json!("RESOLVED_BY_STAFF"));

    let (again, conflict) = books
        .post(
            &format!("{base}/resolve"),
            json!({"reasonCode": "OTHER", "reason": "Once more", "reference": "X"}),
        )
        .await;
    assert_eq!(again, StatusCode::CONFLICT);
    assert_eq!(conflict["error"], json!("DIFFERENCE_STATE_CONFLICT"));

    books.reconcile(day).await;
    assert_eq!(
        books.differences().await,
        [difference(
            &unknown,
            "ONLY_AT_THE_BANK",
            "RESOLVED",
            None,
            Some(400)
        )]
    );
    let (_, open) = books
        .get("/banking/statement-reconciliation/differences")
        .await;
    assert_eq!(open["differences"], json!([]));
    let (_, all) = books
        .get("/banking/statement-reconciliation/differences?state=all")
        .await;
    assert_eq!(all["differences"].as_array().unwrap().len(), 1);

    let (_, history) = books.get(&format!("{base}/changes")).await;
    let rows: Vec<(String, String, Value, Value)> = history["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["action"].as_str().unwrap().to_owned(),
                row["changedBy"].as_str().unwrap().to_owned(),
                row["staff"].clone(),
                row["reference"].clone(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                "RESOLVE".to_owned(),
                "STAFF".to_owned(),
                json!(STAFF),
                json!("BANK-CASE-12")
            ),
            (
                "INVESTIGATE".to_owned(),
                "STAFF".to_owned(),
                json!(STAFF),
                Value::Null
            ),
            (
                "FOUND".to_owned(),
                "SYSTEM".to_owned(),
                Value::Null,
                Value::Null
            ),
        ]
    );
    let (_, runs) = books.get("/banking/statement-reconciliation/runs").await;
    assert_eq!(runs["runs"][0]["day"], json!(day.to_string()));
    assert_eq!(runs["runs"][0]["outcome"], json!("MATCHED"));
    assert_eq!(runs["runs"][0]["attempts"], json!(2));
}

#[tokio::test]
async fn an_action_without_a_staff_member_or_on_an_unknown_difference_is_refused() {
    let books = Books::start().await;

    let response = books
        .client
        .post(format!(
            "{}/banking/statement-reconciliation/differences/1/investigate",
            books.service
        ))
        .json(&json!({"reasonCode": "OTHER", "reason": "No one"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let (missing, answer) = books
        .post(
            "/banking/statement-reconciliation/differences/99/investigate",
            json!({"reasonCode": "OTHER", "reason": "Nothing there"}),
        )
        .await;
    assert_eq!(missing, StatusCode::NOT_FOUND);
    assert_eq!(answer["error"], json!("DIFFERENCE_NOT_FOUND"));
    let (state, _) = books
        .get("/banking/statement-reconciliation/differences?state=open")
        .await;
    assert_eq!(state, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn what_a_difference_found_and_every_change_of_it_are_neither_changed_nor_deleted() {
    let books = Books::start().await;
    let day = books.day(2).await;
    books.only_the_bank_booked(day, 400).await;
    books.reconcile(day).await;

    for refused in [
        "UPDATE bank_statement_difference_change SET reason = 'x'",
        "DELETE FROM bank_statement_difference_change",
        "UPDATE bank_statement_difference SET bank_amount = 1",
        "DELETE FROM bank_statement_difference",
        "UPDATE bank_statement SET closing_balance = 1",
        "DELETE FROM bank_statement_line",
    ] {
        assert!(
            sqlx::query(refused)
                .execute(books.database.pool())
                .await
                .is_err(),
            "{refused}"
        );
    }
    books
        .sql("UPDATE bank_statement_difference SET state = 'RESOLVED', resolution = 'RESOLVED_BY_STAFF', resolved_at = now()")
        .await;
    assert!(
        sqlx::query("UPDATE bank_statement_difference SET state = 'OPEN', resolution = NULL, resolved_at = NULL")
            .execute(books.database.pool())
            .await
            .is_err()
    );
}

impl Books {
    async fn moved(
        &self,
        request_id: &str,
        into_the_company: bool,
        amount: i64,
        booked: (Date, &str),
    ) {
        let company = company_account();
        let transfer = if into_the_company {
            company.receive(
                request_id,
                Some("KB".to_owned()),
                Some("200-1".to_owned()),
                amount,
            )
        } else {
            company.send(
                request_id,
                Some("KB".to_owned()),
                Some("100-1".to_owned()),
                amount,
            )
        };
        self.banking.transfer(&transfer).await.unwrap();
        self.booked_on(request_id, booked.0, booked.1).await;
    }

    async fn balance(&self, query: &str) -> (StatusCode, Value) {
        self.get(&format!("/banking/statement-reconciliation/balance{query}"))
            .await
    }
}

#[tokio::test]
async fn the_balance_of_a_reconciled_day_says_what_explains_the_gap_between_our_transfers_and_the_statement()
 {
    let books = Books::start().await;
    let day = books.day(3).await;
    let earlier = new_request_id();
    books
        .moved(&earlier, true, 1000, (day - Days::days(1), "9 hours"))
        .await;
    books
        .requested_on(&earlier, day - Days::days(1), "9 hours")
        .await;
    for (request_id, into_the_company, amount) in [
        ("settlement-77", false, 300),
        ("remittance-5-transfer", false, 200),
        ("recharge-9", true, 1000),
    ] {
        books
            .moved(request_id, into_the_company, amount, (day, "10 hours"))
            .await;
        books.requested_on(request_id, day, "10 hours").await;
    }
    books
        .moved("recharge-10", true, 70, (day + Days::days(1), "1 minute"))
        .await;
    books
        .requested_on("recharge-10", day, "23 hours 59 minutes")
        .await;
    books.only_the_bank_booked(day, 50).await;
    books.reconcile(day).await;

    let (status, balance) = books
        .balance(&format!("?after={}", day - Days::days(1)))
        .await;

    assert_eq!(status, StatusCode::OK, "{balance}");
    assert_eq!(
        balance,
        json!({
            "state": "RECONCILED",
            "day": day.to_string(),
            "outcome": null,
            "revision": 1,
            "cutOff": balance["cutOff"],
            "closingBalance": 1550,
            "statementDifferences": -50,
            "bookedAfterTheCutOff": 70,
            "beforeTheFirstStatement": 0,
            "movedRemittances": -200,
            "movedPayouts": -300,
            "movedOther": 2070,
        })
    );
    assert_eq!(balance["cutOff"], format!("{day}T15:00:00Z"));
}

#[tokio::test]
async fn the_balance_names_a_day_not_reconciled_not_due_or_not_begun() {
    let books = Books::start().await;
    let day = books.day(3).await;
    books.paid_on(day, 300).await;
    books.reconcile(day).await;
    books
        .sql(&format!(
            "INSERT INTO pretend_bank_statement_hold (account, day, until) \
             VALUES ('{COMPANY_BANK_ACCOUNT_NUMBER}', '{}', NULL)",
            day + Days::days(1)
        ))
        .await;
    books.reconcile(day + Days::days(1)).await;

    let (_, not_begun) = books.balance("").await;
    let (_, not_reconciled) = books.balance(&format!("?after={day}")).await;
    let (_, not_due) = books
        .balance(&format!("?after={}", books.day(1).await))
        .await;
    let (status, refused) = books.balance("?after=yesterday").await;

    assert_eq!(not_begun["state"], "NOTHING_YET");
    assert_eq!(not_reconciled["state"], "NOT_RECONCILED");
    assert_eq!(not_reconciled["day"], (day + Days::days(1)).to_string());
    assert_eq!(not_reconciled["outcome"], "STATEMENT_NOT_ISSUED");
    assert_eq!(not_reconciled["closingBalance"], Value::Null);
    assert_eq!(not_due["state"], "NOT_DUE_YET");
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refused["error"], "INVALID_DAY");
}

impl Books {
    async fn reconciled_a_day_ago(&self, day: Date) {
        self.sql(&format!(
            "UPDATE bank_statement_run SET reconciled_at = reconciled_at - interval '1 day', \
               last_rechecked_at = last_rechecked_at - interval '1 day' WHERE day = '{day}'"
        ))
        .await;
    }

    async fn run_of(&self, day: Date) -> Value {
        let (_, runs) = self.get("/banking/statement-reconciliation/runs").await;
        runs["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|run| run["day"] == day.to_string())
            .cloned()
            .unwrap()
    }

    async fn revisions(&self, day: Date) -> Value {
        let (status, body) = self
            .get(&format!(
                "/banking/statement-reconciliation/statements/{day}"
            ))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn all_differences(&self) -> Vec<Value> {
        let (_, body) = self
            .get("/banking/statement-reconciliation/differences?state=all")
            .await;
        body["differences"].as_array().unwrap().clone()
    }
}

#[tokio::test]
async fn a_corrected_statement_is_kept_as_a_new_revision_and_what_it_took_away_is_closed_by_the_correction()
 {
    let books = Books::start().await;
    let day = books.day(3).await;
    let paid = books.paid_on(day, 300).await;
    let unknown = books.only_the_bank_booked(day, 400).await;
    books.reconcile(day).await;
    let bank = PretendBank::new(books.database.clone(), crate::support::business_zone());
    bank.correct_booking(&unknown, None).await;
    bank.correct_booking(&paid, Some(310)).await;
    books.reconciled_a_day_ago(day).await;

    books.reconciliation.reconcile_due_days().await.unwrap();

    let revisions = books.revisions(day).await;
    let listed = revisions["revisions"].as_array().unwrap();
    assert_eq!(listed.len(), 2, "{revisions}");
    assert_eq!(listed[0]["revision"], 2);
    assert_eq!(listed[0]["inForce"], true);
    assert_eq!(listed[1]["inForce"], false);
    assert_eq!(listed[1]["changes"], Value::Null);
    let changes = &listed[0]["changes"];
    assert_eq!(
        changes["closingBalance"],
        json!({ "before": 100, "after": -310 })
    );
    assert_eq!(changes["linesRemoved"][0]["requestId"], unknown.as_str());
    assert_eq!(changes["amountsChanged"][0]["requestId"], paid.as_str());
    assert_eq!(changes["amountsChanged"][0]["before"], -300);
    assert_eq!(changes["amountsChanged"][0]["after"], -310);
    assert_eq!(changes["linesAdded"], json!([]));
    let run = books.run_of(day).await;
    assert_eq!(run["revision"], 2);
    assert_eq!(run["rechecks"], 1);
    let by_request: Vec<(String, String, Value, Value)> = books
        .all_differences()
        .await
        .iter()
        .map(|difference| {
            (
                difference["requestId"].as_str().unwrap().to_owned(),
                difference["kind"].as_str().unwrap().to_owned(),
                difference["revision"].clone(),
                difference["resolution"].clone(),
            )
        })
        .collect();
    assert!(
        by_request.contains(&(
            unknown.clone(),
            "ONLY_AT_THE_BANK".to_owned(),
            json!(1),
            json!("CORRECTED_BY_THE_BANK")
        )),
        "{by_request:?}"
    );
    assert!(
        by_request.contains(&(
            paid.clone(),
            "AMOUNT_DIFFERS".to_owned(),
            json!(2),
            Value::Null
        )),
        "{by_request:?}"
    );
    let corrected: Vec<(String, String, Option<i32>)> = sqlx::query_as(
        "SELECT d.request_id, c.action, c.revision FROM bank_statement_difference_change c \
         JOIN bank_statement_difference d USING (difference_id) \
         WHERE c.changed_by = 'SYSTEM' ORDER BY d.request_id = $1 DESC, c.change_id",
    )
    .bind(&unknown)
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        corrected,
        [
            (unknown.clone(), "FOUND".to_owned(), Some(1)),
            (unknown.clone(), "CORRECTED_BY_THE_BANK".to_owned(), Some(2)),
            (paid.clone(), "FOUND".to_owned(), Some(2)),
        ]
    );
}

#[tokio::test]
async fn a_correction_that_changes_what_a_person_resolved_shows_it_to_a_person_again() {
    let books = Books::start().await;
    let day = books.day(3).await;
    let unknown = books.only_the_bank_booked(day, 400).await;
    books.reconcile(day).await;
    let first = books.all_differences().await[0]["differenceId"].clone();
    let (status, _) = books
        .post(
            &format!("/banking/statement-reconciliation/differences/{first}/resolve"),
            json!({ "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "A deposit of a customer", "reference": "BANK-CASE-1" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    PretendBank::new(books.database.clone(), crate::support::business_zone())
        .correct_booking(&unknown, Some(450))
        .await;
    books.reconciled_a_day_ago(day).await;

    books.reconciliation.reconcile_due_days().await.unwrap();

    let open: Vec<Value> = books
        .all_differences()
        .await
        .into_iter()
        .filter(|difference| difference["state"] == "OPEN")
        .collect();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0]["requestId"], unknown.as_str());
    assert_eq!(open[0]["bankAmount"], 450);
    assert_eq!(open[0]["revision"], 2);
    assert_eq!(open[0]["followsDifferenceId"], first);
}

#[tokio::test]
async fn a_reconciled_day_is_asked_again_once_a_day_within_the_set_days_and_an_unchanged_statement_is_kept_once()
 {
    let books = Books::start().await;
    let day = books.day(3).await;
    let long_ago = books
        .day(3 + i64::from(banking_service::STATEMENT_RECHECK_DAYS_UNSET) + 2)
        .await;
    books.paid_on(day, 300).await;
    books.paid_on(long_ago, 100).await;
    books.reconcile(long_ago).await;
    books.reconcile(day).await;
    books.reconciled_a_day_ago(day).await;
    books.reconciled_a_day_ago(long_ago).await;

    books.reconciliation.reconcile_due_days().await.unwrap();
    books.reconciliation.reconcile_due_days().await.unwrap();

    let run = books.run_of(day).await;
    assert_eq!(run["rechecks"], 1);
    assert_eq!(run["revision"], 1);
    assert_ne!(run["lastRecheckedAt"], Value::Null);
    assert_eq!(
        books.revisions(day).await["revisions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(books.run_of(long_ago).await["rechecks"], 0);
}

#[tokio::test]
async fn the_balance_of_a_corrected_day_is_the_closing_balance_of_the_revision_in_force() {
    let books = Books::start().await;
    let day = books.day(3).await;
    let unknown = books.only_the_bank_booked(day, 400).await;
    books.reconcile(day).await;
    PretendBank::new(books.database.clone(), crate::support::business_zone())
        .correct_booking(&unknown, Some(450))
        .await;
    books.reconciled_a_day_ago(day).await;
    books.reconciliation.reconcile_due_days().await.unwrap();

    let (_, balance) = books
        .get(&format!(
            "/banking/statement-reconciliation/balance?after={}",
            day - Days::days(1)
        ))
        .await;

    assert_eq!(balance["closingBalance"], 450, "{balance}");
    assert_eq!(balance["revision"], 2);
}

#[path = "statements/continuity.rs"]
mod continuity;

const BATCH: &str = "payout-batch-01997c3f-0000-7000-8000-000000000077";

async fn confirmed_payout() -> Books {
    let books = Books::start().await;
    let day = books.day(2).await;
    books.sql("INSERT INTO merchant_bank_account (account_id,merchant_id,bank_code,account_number) VALUES (1,13,'004','100-1')").await;
    books.sql("INSERT INTO payout_designation (merchant_id,revision,account_id,holder_business_number,source,actor,designated_at,eligible_at)
              VALUES (13,1,1,'0000000017','MERCHANT','13',now() - interval '9 days',now() - interval '7 days')").await;
    books.sql("INSERT INTO payout_batch_attempt (batch_id,attempt_key,merchant_id,account_id,designation_revision,payout_day,amount,currency,control_incarnation,control_revision)
              VALUES ('01997c3f-0000-7000-8000-000000000077','payout-batch-01997c3f-0000-7000-8000-000000000077',13,1,1,current_date,500,'KRW',gen_random_uuid(),4)").await;
    books.execute("UPDATE payout_batch_attempt SET recorded_at = ($2::timestamp + $3::interval) AT TIME ZONE $4 WHERE attempt_key = $1",
        BATCH, day, "10 hours").await;
    sqlx::query(
        "INSERT INTO pretend_bank_received_transfer
        (request_id, bank_decision, money_moved, amount, from_account, to_account)
        VALUES ($2,'ACCEPTED',true,500,$1,'100-1')",
    )
    .bind(COMPANY_BANK_ACCOUNT_NUMBER)
    .bind(BATCH)
    .execute(books.database.pool())
    .await
    .unwrap();
    books.booked_on(BATCH, day, "10 hours").await;
    books.sql("INSERT INTO payout_batch_delivery (batch_id,kind,transaction_number,acknowledged_at)
              SELECT '01997c3f-0000-7000-8000-000000000077', 'MOVEMENT', transaction_number, now() FROM pretend_bank_received_transfer").await;
    books
}

#[tokio::test]
async fn a_different_bank_number_or_an_unconfirmed_movement_does_not_match_the_payout() {
    for change in [
        "UPDATE payout_batch_delivery SET transaction_number = transaction_number + 1",
        "UPDATE payout_batch_delivery SET acknowledged_at = NULL",
    ] {
        let books = confirmed_payout().await;
        books.sql(change).await;
        let run = books.reconcile(books.day(2).await).await;
        assert_eq!((run.matched, run.differences), (0, 1), "{change}");
    }
}

#[tokio::test]
async fn a_confirmed_batch_matches_its_line_without_a_general_transfer() {
    let books = confirmed_payout().await;
    let day = books.day(2).await;
    let run = books.reconcile(day).await;
    assert_eq!((run.matched, run.differences), (1, 0));
    let (_, balance) = books
        .balance(&format!("?after={}", day - Days::days(1)))
        .await;
    assert_eq!(balance["movedPayouts"], -500);
    assert_eq!(balance["statementDifferences"], 0);
}

const HELD: &str = "INSERT INTO payout_batch_delivery (batch_id, kind, hold_number, held_because, held_on, sent_back) SELECT batch_id, 'HOLD', 1, 'BANK_ANSWER', '', 'NOTHING' FROM payout_batch_attempt";
const RETURN: &str = "of-the-bank-8";

impl Books {
    async fn returned(&self, day: Date, at: &str, told: bool) {
        self.sql(&format!(
            "WITH back AS (INSERT INTO pretend_bank_received_transfer
                 (request_id, bank_decision, money_moved, amount, from_account, to_account)
               SELECT '{RETURN}', 'ACCEPTED', true, amount, to_account, from_account
               FROM pretend_bank_received_transfer WHERE request_id = '{BATCH}' RETURNING transaction_number),
             link AS (INSERT INTO pretend_bank_return (original_number, return_number)
               SELECT sent.transaction_number, back.transaction_number
               FROM pretend_bank_received_transfer sent, back WHERE sent.request_id = '{BATCH}' RETURNING return_number)
             INSERT INTO payout_batch_delivery (batch_id, kind, transaction_number, acknowledged_at)
             SELECT batch_id, 'RETURN', return_number, CASE WHEN {told} THEN now() END
             FROM payout_batch_attempt, link"
        ))
        .await;
        self.booked_on(RETURN, day, at).await;
    }

    async fn payouts_of(&self, day: Date) -> [i64; 4] {
        let (_, balance) = self
            .balance(&format!("?after={}", day - Days::days(1)))
            .await;
        [
            "movedPayouts",
            "movedOther",
            "statementDifferences",
            "bookedAfterTheCutOff",
        ]
        .map(|named| {
            balance[named]
                .as_i64()
                .unwrap_or_else(|| panic!("{balance}"))
        })
    }
}

#[tokio::test]
async fn a_movement_and_its_return_match_one_line_each_also_on_a_held_batch() {
    for held in [false, true] {
        let books = confirmed_payout().await;
        let day = books.day(2).await;
        books.returned(day, "11 hours", true).await;
        if held {
            books.sql(HELD).await;
        }

        let run = books.reconcile(day).await;

        assert_eq!((run.matched, run.differences), (2, 0), "held: {held}");
        assert_eq!(books.payouts_of(day).await, [0, 0, 0, 0], "held: {held}");
    }
}

#[tokio::test]
async fn a_return_of_the_next_day_counts_as_a_payout_from_that_day() {
    let books = confirmed_payout().await;
    let day = books.day(2).await;
    let next = day + Days::days(1);
    books.returned(next, "9 hours", true).await;

    assert_eq!(books.reconcile(day).await.matched, 1);
    assert_eq!(books.reconcile(next).await.differences, 0);

    assert_eq!(books.payouts_of(day).await, [-500, 0, 0, 0]);
    assert_eq!(books.payouts_of(next).await, [0, 0, 0, 0]);
}

#[tokio::test]
async fn a_return_the_ledger_did_not_take_or_the_bank_lists_otherwise_is_a_difference() {
    for (told, change) in [
        (false, "SELECT 1"),
        (
            true,
            "UPDATE pretend_bank_received_transfer SET amount = 499 WHERE request_id = 'of-the-bank-8'",
        ),
    ] {
        let books = confirmed_payout().await;
        let day = books.day(2).await;
        books.returned(day, "11 hours", told).await;
        books.sql(change).await;

        let run = books.reconcile(day).await;

        assert_eq!((run.matched, run.differences), (1, 1), "{change}");
        assert_eq!(books.differences().await[0].0, RETURN);
    }
}
