mod support;

use std::{sync::Arc, time::Duration};

use jaypay_common::{database::Database, metrics::Metrics};
use money_service::{
    BALANCE_TIMING, Balances, DEADLINE_ATTEMPTS, Settings,
    adapter::{bank_balance::BalanceTiming, metrics::BankBalanceGauges, revision::RevisionTiming},
    bank_balances,
    domain::{
        checkpoint::{RevisionBatch, RevisionRun},
        steps::RecountRun,
    },
};
use sqlx::{Postgres as Pg, Transaction};
use support::{
    NOWHERE, Postgres, RECHARGE_TIMING, TEST_TIMEOUT,
    bank_statement::{PretendBanking, reconciled},
};

const D1: &str = "2026-01-10";
const D2: &str = "2026-01-11";
const D3: &str = "2026-01-12";
const D4: &str = "2026-01-13";
const BEFORE_D1: &str = "2026-01-10T09:00:00Z";
const BEFORE_D2: &str = "2026-01-11T09:00:00Z";

struct Books {
    database: Database,
    banking: PretendBanking,
    balances: Arc<Balances>,
    settings: Settings,
    metrics: Metrics,
    last_day: std::sync::Mutex<String>,
    _postgres: Postgres,
}

impl Books {
    async fn start() -> Self {
        Self::revising(BALANCE_TIMING.revises).await
    }

    async fn revising(revises: RevisionTiming) -> Self {
        let postgres = Postgres::start().await;
        let database = postgres.database().await;
        let banking = PretendBanking::default();
        let settings = Settings {
            membership: jaypay_common::http_client::Url::parse(NOWHERE).unwrap(),
            banking: banking.start().await,
            request_timeout: TEST_TIMEOUT,
            recharge: RECHARGE_TIMING,
            deadline_attempts: DEADLINE_ATTEMPTS,
            tiers: support::owner_tiers(),
            approval_waits_at_most: support::APPROVAL_WAITS_AT_MOST,
            holds_open: true,
            top_ups_open: true,
            starts_top_ups: true,
            compares_bank_balances: true,
            failpoints: Arc::default(),
        };
        let metrics = Metrics::default();
        let balances = Arc::new(Self::instance_on(&database, &settings, &metrics, revises));
        Self {
            database,
            banking,
            balances,
            settings,
            metrics,
            last_day: std::sync::Mutex::new(String::new()),
            _postgres: postgres,
        }
    }

    fn instance_on(
        database: &Database,
        settings: &Settings,
        metrics: &Metrics,
        revises: RevisionTiming,
    ) -> Balances {
        bank_balances(
            database.clone(),
            settings,
            BankBalanceGauges::new(metrics),
            metrics.clone(),
            BalanceTiming {
                revises,
                ..BALANCE_TIMING
            },
        )
        .unwrap()
    }

    fn other_instance(&self) -> Balances {
        Self::instance_on(
            &self.database,
            &self.settings,
            &Metrics::default(),
            BALANCE_TIMING.revises,
        )
    }

    async fn sql(&self, sql: &str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(self._postgres.owner().await.pool())
            .await
            .unwrap();
    }

    async fn sql_counted(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn refused(&self, sql: &str) -> String {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(self._postgres.owner().await.pool())
            .await
            .unwrap_err()
            .as_database_error()
            .and_then(|failure| failure.constraint().map(str::to_owned))
            .unwrap_or_default()
    }

    async fn booked(&self, key: &str, at: &str, amount: i64) {
        self.sql(&entry(key, at, amount)).await;
    }

    async fn open(&self, key: &str, at: &str, amount: i64) -> Transaction<'static, Pg> {
        let mut open = self.database.pool().begin().await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(entry(key, at, amount)))
            .execute(&mut *open)
            .await
            .unwrap();
        open
    }

    async fn holding(&self, table: &str) -> Transaction<'static, Pg> {
        let mut holding = self._postgres.owner().await.pool().begin().await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE"
        )))
        .execute(&mut *holding)
        .await
        .unwrap();
        holding
    }

    async fn completed(&self, day: &str) {
        self.completed_with(day, reconciled(day, 0, [0, 0, 0], [0, 0]))
            .await;
    }

    async fn completed_with_cut_off(&self, day: &str, cut_off: &str) {
        let mut answer = reconciled(day, 0, [0, 0, 0], [0, 0]);
        answer["cutOff"] = cut_off.into();
        self.completed_with(day, answer).await;
    }

    async fn completed_with(&self, day: &str, answer: serde_json::Value) {
        let after = std::mem::replace(&mut *self.last_day.lock().unwrap(), day.to_owned());
        self.banking.answer(&after, answer);
        self.balances.compare_due_days().await.unwrap();
        let completed: bool = sqlx::query_scalar(
            "SELECT compared_at IS NOT NULL FROM bank_balance_comparison WHERE day = $1::date",
        )
        .bind(day)
        .fetch_one(self.database.pool())
        .await
        .unwrap();
        assert!(completed, "{day} was not completed");
    }

    async fn revise(&self) -> RevisionRun {
        self.balances.revise().await
    }

    async fn as_if_checked_by_no_release(&self, days: &[&str]) {
        for day in days {
            self.sql(&format!(
                "DELETE FROM bank_balance_revision_work WHERE check_id IN ( \
                   SELECT late.check_id FROM bank_balance_late_entry_check late \
                   JOIN bank_balance_comparison comparison ON comparison.observation_id = late.observation_id \
                   WHERE comparison.day = '{day}'); \
                 DELETE FROM bank_balance_late_entry_check WHERE observation_id = \
                   (SELECT observation_id FROM bank_balance_comparison WHERE day = '{day}')"
            ))
            .await;
        }
    }

    async fn checks(&self) -> Vec<(String, String, Option<String>)> {
        sqlx::query_as(
            "SELECT checked.day::text, late.result, base.day::text \
             FROM bank_balance_late_entry_check late \
             JOIN bank_balance_observation checked ON checked.observation_id = late.observation_id \
             LEFT JOIN bank_balance_observation base ON base.observation_id = late.base_observation_id \
             ORDER BY late.check_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn works(&self) -> Vec<Work> {
        sqlx::query_as(
            "SELECT first_day::text, last_day::text, next_day::text, days_inspected, days_revised, \
               ended_at IS NOT NULL AS ended \
             FROM bank_balance_revision_work ORDER BY work_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn revisions(&self) -> Vec<Revision> {
        sqlx::query_as(
            "SELECT day::text, number, changed_from_the_original, \
               changed_from_the_last_accepted \
             FROM bank_balance_comparison_revision ORDER BY revision_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn days_revised(&self) -> Vec<(String, i32)> {
        self.revisions()
            .await
            .into_iter()
            .map(|revision| (revision.day, revision.number))
            .collect()
    }

    fn gauge(&self, name: &str) -> String {
        self.metrics
            .encode()
            .lines()
            .find(|line| line.split([' ', '{']).next() == Some(name))
            .unwrap_or_default()
            .to_owned()
    }
}

fn entry(key: &str, at: &str, amount: i64) -> String {
    format!(
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('{key}', '{at}'::timestamptz); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
           VALUES ('{key}', 'BANK', '', {amount}), ('{key}', 'WALLET', '7', {opposite})",
        opposite = -amount
    )
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Work {
    first_day: String,
    last_day: String,
    next_day: String,
    days_inspected: i32,
    days_revised: i32,
    ended: bool,
}

fn work(range: (&str, &str), next_day: &str, inspected: i32, revised: i32, ended: bool) -> Work {
    Work {
        first_day: range.0.to_owned(),
        last_day: range.1.to_owned(),
        next_day: next_day.to_owned(),
        days_inspected: inspected,
        days_revised: revised,
        ended,
    }
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Revision {
    day: String,
    number: i32,
    changed_from_the_original: Vec<i64>,
    changed_from_the_last_accepted: Vec<i64>,
}

fn other(amount: i64, entries: i64) -> Vec<i64> {
    vec![0, 0, 0, amount, 0, entries, entries]
}

fn check(day: &str, result: &str, base: Option<&str>) -> (String, String, Option<String>) {
    (day.to_owned(), result.to_owned(), base.map(str::to_owned))
}

const ONE_AT_A_TIME: RevisionTiming = RevisionTiming {
    checks_at_once: 1,
    days_at_once: 1,
    for_at_most: BALANCE_TIMING.revises.for_at_most,
};

#[tokio::test]
async fn a_late_entry_between_two_days_completed_before_the_checks_is_found_by_the_catch_up_and_revises_the_first()
 {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    let twelve = books.open("top-up-12", BEFORE_D1, 400).await;
    books.completed(D1).await;
    twelve.commit().await.unwrap();
    books.completed(D2).await;
    books.as_if_checked_by_no_release(&[D1, D2]).await;
    let outcomes_before: Vec<(String, String)> =
        sqlx::query_as("SELECT day::text, outcome FROM bank_balance_comparison ORDER BY day")
            .fetch_all(books.database.pool())
            .await
            .unwrap();
    let shadow_before = books.gauge("jaypay_bank_balance_shadow_days");

    let run = books.revise().await;

    assert_eq!(
        run,
        RevisionRun {
            checks: RevisionBatch::Ran(2),
            days: RevisionBatch::Ran(2)
        }
    );
    assert_eq!(
        books.checks().await,
        [check(D1, "FIRST", None), check(D2, "LATE_ENTRY", Some(D1))]
    );
    assert_eq!(
        books.revisions().await,
        [Revision {
            day: D1.to_owned(),
            number: 1,
            changed_from_the_original: other(400, 1),
            changed_from_the_last_accepted: other(400, 1),
        }]
    );
    assert_eq!(
        books.works().await,
        [work((D1, D2), "2026-01-12", 2, 1, true)]
    );
    let outcomes_after: Vec<(String, String)> =
        sqlx::query_as("SELECT day::text, outcome FROM bank_balance_comparison ORDER BY day")
            .fetch_all(books.database.pool())
            .await
            .unwrap();
    assert_eq!(outcomes_after, outcomes_before);
    assert_eq!(
        books.gauge("jaypay_bank_balance_shadow_days"),
        shadow_before
    );
}

#[tokio::test]
async fn a_day_completed_without_its_check_during_a_rollout_is_checked_at_the_next_look_and_the_day_after_it_too()
 {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D2, 50).await;
    books.completed(D2).await;
    books.as_if_checked_by_no_release(&[D2]).await;
    late.commit().await.unwrap();
    books.completed(D3).await;

    assert_eq!(books.checks().await, [check(D1, "FIRST", None)]);
    assert_eq!(
        books.gauge("jaypay_bank_balance_originals_not_checked"),
        "jaypay_bank_balance_originals_not_checked 2.0"
    );

    books.revise().await;

    assert_eq!(
        books.checks().await,
        [
            check(D1, "FIRST", None),
            check(D2, "NO_CHANGE", Some(D1)),
            check(D3, "LATE_ENTRY", Some(D2))
        ]
    );
    assert_eq!(books.days_revised().await, [(D2.to_owned(), 1)]);
    assert_eq!(
        books.gauge("jaypay_bank_balance_originals_not_checked"),
        "jaypay_bank_balance_originals_not_checked 0.0"
    );
}

#[tokio::test]
async fn a_day_completed_after_its_check_and_its_work_were_written_in_the_same_transaction() {
    let books = Books::start().await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 70).await;
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;

    assert_eq!(
        books.checks().await,
        [
            check(D1, "FIRST", None),
            check(D2, "NO_CHANGE", Some(D1)),
            check(D3, "LATE_ENTRY", Some(D2))
        ]
    );
    assert_eq!(books.works().await, [work((D1, D3), D1, 0, 0, false)]);
    assert!(books.revisions().await.is_empty());

    books.revise().await;

    assert_eq!(
        books.days_revised().await,
        [(D1.to_owned(), 1), (D2.to_owned(), 1)]
    );
}

#[tokio::test]
async fn an_entry_dated_between_a_cut_off_behind_an_earlier_one_and_that_one_is_found_through_the_later_cut_off()
 {
    let books = Books::start().await;
    books.completed(D1).await;
    let late = books.open("top-up-late", "2026-01-10T13:00:00Z", 90).await;
    books
        .completed_with_cut_off(D2, "2026-01-10T12:00:00Z")
        .await;
    late.commit().await.unwrap();
    books.completed(D3).await;
    books.revise().await;

    assert_eq!(
        books.checks().await,
        [
            check(D1, "FIRST", None),
            check(D2, "NO_CHANGE", Some(D1)),
            check(D3, "LATE_ENTRY", Some(D1))
        ]
    );
    assert_eq!(
        books.works().await,
        [work((D1, D3), "2026-01-13", 3, 1, true)]
    );
    assert_eq!(books.days_revised().await, [(D1.to_owned(), 1)]);
}

#[tokio::test]
async fn a_check_that_fails_while_its_day_completes_leaves_the_day_completed_and_is_caught_up() {
    let books = Books::start().await;
    books.completed(D1).await;
    let held = books.holding("bank_balance_late_entry_check").await;

    books.completed(D2).await;

    held.rollback().await.unwrap();
    assert_eq!(books.checks().await, [check(D1, "FIRST", None)]);
    books.revise().await;
    assert_eq!(
        books.checks().await,
        [check(D1, "FIRST", None), check(D2, "NO_CHANGE", Some(D1))]
    );
}

#[tokio::test]
async fn a_day_without_evidence_is_no_base_and_no_revision_and_is_counted_as_not_revisable() {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 30).await;
    let held = books.holding("bank_balance_checkpoint_state").await;
    books.completed(D2).await;
    held.rollback().await.unwrap();
    late.commit().await.unwrap();
    books.completed(D3).await;
    books.revise().await;

    assert_eq!(
        books.checks().await,
        [check(D1, "FIRST", None), check(D3, "LATE_ENTRY", Some(D1))]
    );
    assert_eq!(
        books.works().await,
        [work((D1, D3), "2026-01-13", 3, 1, true)]
    );
    assert_eq!(books.days_revised().await, [(D1.to_owned(), 1)]);
    assert_eq!(
        books.gauge("jaypay_bank_balance_days_not_revisable"),
        "jaypay_bank_balance_days_not_revisable 1.0"
    );
}

#[tokio::test]
async fn late_entries_of_equal_and_opposite_amounts_change_the_counts_and_revise_the_day() {
    let books = Books::start().await;
    books.completed(D1).await;
    let mut late = books.open("top-up-in", BEFORE_D1, 100).await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(entry("top-up-out", BEFORE_D1, -100)))
        .execute(&mut *late)
        .await
        .unwrap();
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;
    books.revise().await;

    let revisions = books.revisions().await;
    assert_eq!(revisions[0].day, D1);
    assert_eq!(revisions[0].changed_from_the_original, other(0, 2));
}

#[tokio::test]
async fn a_watermark_held_over_two_days_gives_one_revision_of_the_day_the_entry_was_late_for() {
    let books = Books::start().await;
    let mut pinning = books.database.pool().begin().await.unwrap();
    sqlx::query("SELECT pg_current_xact_id()")
        .execute(&mut *pinning)
        .await
        .unwrap();
    books.completed(D1).await;
    books.booked("top-up-late", BEFORE_D1, 60).await;
    books.completed(D2).await;
    pinning.commit().await.unwrap();
    books.completed(D3).await;
    books.revise().await;
    books.completed(D4).await;
    books.revise().await;

    assert_eq!(books.days_revised().await, [(D1.to_owned(), 1)]);
    let read_after: bool = sqlx::query_scalar(
        "SELECT bool_and(revision.read_xmin > original.observed_watermark) \
         FROM bank_balance_comparison_revision revision \
         JOIN bank_balance_observation original ON original.observation_id = revision.original_observation_id",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert!(read_after);
}

#[tokio::test]
async fn a_late_commit_with_no_bank_day_after_it_waits_for_the_next_completion_and_its_work_needs_none()
 {
    let books = Books::start().await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 80).await;
    books.completed(D2).await;
    late.commit().await.unwrap();

    books.revise().await;
    assert!(books.works().await.is_empty());

    books.completed(D3).await;
    assert_eq!(books.works().await.len(), 1);

    let restarted = books.other_instance();
    restarted.revise().await;

    assert_eq!(
        books.days_revised().await,
        [(D1.to_owned(), 1), (D2.to_owned(), 1)]
    );
    assert!(books.works().await[0].ended);
}

#[tokio::test]
async fn three_affected_days_with_a_budget_of_one_are_revised_one_a_run_in_order() {
    let books = Books::revising(ONE_AT_A_TIME).await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 20).await;
    books.completed(D2).await;
    books.completed(D3).await;
    late.commit().await.unwrap();
    books.completed(D4).await;

    let mut revised = Vec::new();
    for _ in 0..3 {
        books.revise().await;
        revised.push(books.days_revised().await.len());
    }
    books.revise().await;

    assert_eq!(revised, [1, 2, 3]);
    assert_eq!(
        books.days_revised().await,
        [(D1.to_owned(), 1), (D2.to_owned(), 1), (D3.to_owned(), 1)]
    );
    assert_eq!(
        books.works().await,
        [work((D1, D4), "2026-01-14", 4, 3, true)]
    );
}

impl Books {
    async fn three_days_completed_while_twelve_is_open_then_checked(&self) {
        self.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
        let twelve = self.open("top-up-12", BEFORE_D1, 400).await;
        self.completed(D1).await;
        self.completed(D2).await;
        self.completed(D3).await;
        twelve.commit().await.unwrap();
        self.as_if_checked_by_no_release(&[D1, D2, D3]).await;
        for _ in 0..3 {
            self.sql("UPDATE bank_balance_revision_work SET algorithm_version = -1")
                .await;
            self.revise().await;
        }
        assert_eq!(self.checks().await.len(), 3);
        self.every_work_runnable().await;
    }

    async fn only_the_work_numbered(&self, index: usize) {
        self.sql(&format!(
            "UPDATE bank_balance_revision_work SET algorithm_version = \
               CASE WHEN work_id = (SELECT work_id FROM bank_balance_revision_work \
                 ORDER BY work_id OFFSET {index} LIMIT 1) THEN 1 ELSE -1 END \
             WHERE ended_at IS NULL"
        ))
        .await;
    }

    async fn every_work_runnable(&self) {
        self.sql("UPDATE bank_balance_revision_work SET algorithm_version = 1")
            .await;
    }
}

#[tokio::test]
async fn one_late_entry_found_from_two_bases_gives_two_works_and_revises_each_day_once() {
    let books = Books::revising(ONE_AT_A_TIME).await;
    books
        .three_days_completed_while_twelve_is_open_then_checked()
        .await;

    assert_eq!(
        books.checks().await,
        [
            check(D1, "FIRST", None),
            check(D2, "LATE_ENTRY", Some(D1)),
            check(D3, "LATE_ENTRY", Some(D2))
        ]
    );
    for _ in 0..8 {
        books.revise().await;
    }

    assert_eq!(
        books.days_revised().await,
        [(D1.to_owned(), 1), (D2.to_owned(), 1), (D3.to_owned(), 1)]
    );
    assert!(books.works().await.iter().all(|work| work.ended));
}

#[tokio::test]
async fn one_late_entry_found_from_two_bases_revises_each_day_once_when_the_newer_work_runs_first_and_after_a_restart()
 {
    let books = Books::revising(ONE_AT_A_TIME).await;
    books
        .three_days_completed_while_twelve_is_open_then_checked()
        .await;

    books.only_the_work_numbered(1).await;
    books.revise().await;
    books.revise().await;
    books.every_work_runnable().await;
    for _ in 0..6 {
        books.other_instance().revise().await;
    }

    assert_eq!(
        books.days_revised().await,
        [(D1.to_owned(), 1), (D2.to_owned(), 1), (D3.to_owned(), 1)]
    );
    assert!(books.works().await.iter().all(|work| work.ended));
}

#[tokio::test]
async fn a_batch_that_fails_writes_nothing_and_the_next_run_writes_each_revision_once() {
    let books = Books::start().await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;
    let held = books.holding("bank_balance_comparison_revision").await;

    let failed = books.revise().await;

    held.rollback().await.unwrap();
    assert_eq!(failed.days, RevisionBatch::Failed);
    assert_eq!(books.works().await, [work((D1, D3), D1, 0, 0, false)]);
    assert_eq!(
        books.gauge("jaypay_bank_balance_revision_batches_failed_total"),
        "jaypay_bank_balance_revision_batches_failed_total 1"
    );

    books.revise().await;
    books.revise().await;

    assert_eq!(
        books.days_revised().await,
        [(D1.to_owned(), 1), (D2.to_owned(), 1)]
    );
}

#[tokio::test]
async fn two_instances_revising_at_once_revise_each_day_once() {
    let books = Books::start().await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;
    let other = books.other_instance();

    tokio::join!(books.revise(), other.revise());

    assert_eq!(
        books.days_revised().await,
        [(D1.to_owned(), 1), (D2.to_owned(), 1)]
    );
}

#[tokio::test]
async fn a_second_change_after_a_revision_is_a_second_revision_and_two_changes_before_a_read_are_one()
 {
    let books = Books::start().await;
    books.completed(D1).await;
    let first = books.open("top-up-first", BEFORE_D1, 10).await;
    books.completed(D2).await;
    first.commit().await.unwrap();
    books.completed(D3).await;
    books.revise().await;
    let second = books.open("top-up-second", BEFORE_D1, 20).await;
    books.completed(D4).await;
    second.commit().await.unwrap();
    let third = books.open("top-up-third", BEFORE_D1, 30).await;
    let fourth = books.open("top-up-fourth", BEFORE_D1, 40).await;
    books.completed("2026-01-14").await;
    books.revise().await;
    third.commit().await.unwrap();
    fourth.commit().await.unwrap();
    books.completed("2026-01-15").await;
    books.revise().await;

    let of_the_first_day: Vec<(i32, Vec<i64>, Vec<i64>)> = books
        .revisions()
        .await
        .into_iter()
        .filter(|revision| revision.day == D1)
        .map(|revision| {
            (
                revision.number,
                revision.changed_from_the_original,
                revision.changed_from_the_last_accepted,
            )
        })
        .collect();
    assert_eq!(
        of_the_first_day,
        [
            (1, other(10, 1), other(10, 1)),
            (2, other(30, 2), other(20, 1)),
            (3, other(100, 4), other(70, 2))
        ]
    );
}

impl Books {
    async fn difference_resolved_on(&self, day: &str) {
        self.sql(&format!(
            "UPDATE bank_balance_difference SET state = 'RESOLVED', resolution = 'RESOLVED_BY_STAFF', \
               resolved_at = now() WHERE day = '{day}'"
        ))
        .await;
    }

    async fn day_with_a_difference_and_a_late_entry_found(&self) {
        self.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
        self.completed(D1).await;
        let late = self.open("top-up-late", BEFORE_D1, 10).await;
        self.completed(D2).await;
        late.commit().await.unwrap();
        self.completed(D3).await;
    }

    async fn difference_states(&self) -> Vec<(String, String)> {
        sqlx::query_as("SELECT day::text, state FROM bank_balance_difference ORDER BY day")
            .fetch_all(self.database.pool())
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn a_revision_of_a_day_a_person_resolved_is_counted_and_the_difference_stays_resolved() {
    let books = Books::start().await;
    books.day_with_a_difference_and_a_late_entry_found().await;
    books.difference_resolved_on(D1).await;

    books.revise().await;

    assert_eq!(
        books.difference_states().await[0],
        (D1.to_owned(), "RESOLVED".to_owned())
    );
    assert_eq!(
        books.gauge("jaypay_bank_balance_revisions_of_resolved_days"),
        "jaypay_bank_balance_revisions_of_resolved_days 1.0"
    );
    let restarted = Metrics::default();
    Books::instance_on(&books.database, &books.settings, &restarted, ONE_AT_A_TIME)
        .revise()
        .await;
    assert!(
        restarted
            .encode()
            .lines()
            .any(|line| line == "jaypay_bank_balance_revisions_of_resolved_days 1.0")
    );
}

#[tokio::test]
async fn a_resolution_after_the_revision_of_its_day_is_counted_too() {
    let books = Books::start().await;
    books.day_with_a_difference_and_a_late_entry_found().await;
    books.revise().await;
    assert_eq!(
        books.gauge("jaypay_bank_balance_revisions_of_resolved_days"),
        "jaypay_bank_balance_revisions_of_resolved_days 0.0"
    );

    books.difference_resolved_on(D1).await;
    books.revise().await;

    assert_eq!(
        books.gauge("jaypay_bank_balance_revisions_of_resolved_days"),
        "jaypay_bank_balance_revisions_of_resolved_days 1.0"
    );
}

#[tokio::test]
async fn a_line_added_later_to_an_entry_dated_before_a_day_holds_the_work_at_that_day() {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;
    books
        .sql(
            "INSERT INTO bank_balance_integrity_finding (line_id, entry_key, line_posting_xid, \
               entry_posting_xid, account_type, amount, found_by) \
             SELECT line_id, entry_key, posting_xid, NULL, account_type, amount, 'STEP' \
             FROM ledger_line WHERE entry_key = 'top-up-1' AND account_type = 'BANK'",
        )
        .await;

    let run = books.revise().await;

    assert_eq!(run.days, RevisionBatch::Ran(0));
    assert!(books.revisions().await.is_empty());
    assert_eq!(books.works().await, [work((D1, D3), D1, 0, 0, false)]);
}

#[tokio::test]
async fn a_line_added_later_to_an_entry_dated_within_a_later_day_revises_the_days_before_and_holds_the_work_there()
 {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-11T10:00:00Z", 1000).await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;
    books
        .sql(
            "INSERT INTO bank_balance_integrity_finding (line_id, entry_key, line_posting_xid, \
               entry_posting_xid, account_type, amount, found_by) \
             SELECT line_id, entry_key, posting_xid, NULL, account_type, amount, 'STEP' \
             FROM ledger_line WHERE entry_key = 'top-up-1' AND account_type = 'BANK'",
        )
        .await;

    let run = books.revise().await;

    assert_eq!(run.days, RevisionBatch::Ran(1));
    assert_eq!(books.days_revised().await, [(D1.to_owned(), 1)]);
    assert_eq!(books.works().await, [work((D1, D3), D2, 1, 1, false)]);
}

#[tokio::test]
async fn a_line_of_any_account_added_later_to_a_late_entry_is_written_as_a_finding_and_holds_the_day()
 {
    for added in [
        "('top-up-late', 'BANK', '', 5), ('top-up-late', 'WALLET', '7', -5)",
        "('top-up-late', 'WALLET', '7', 5), ('top-up-late', 'WALLET', '8', -5)",
    ] {
        let books = Books::start().await;
        books.completed(D1).await;
        let late = books.open("top-up-late", BEFORE_D1, 10).await;
        books.completed(D2).await;
        late.commit().await.unwrap();
        books.completed(D3).await;
        books
            .sql(&format!(
                "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES {added}"
            ))
            .await;

        let run = books.revise().await;

        assert_eq!(run.days, RevisionBatch::Ran(0), "{added}");
        assert!(books.revisions().await.is_empty(), "{added}");
        assert_eq!(books.works().await, [work((D1, D3), D1, 0, 0, false)]);
        assert_eq!(
            books
                .sql_counted(
                    "SELECT count(*) FROM bank_balance_integrity_finding \
                     WHERE entry_key = 'top-up-late' AND found_by = 'REVISION'"
                )
                .await,
            2,
            "{added}"
        );
    }
}

#[tokio::test]
async fn a_finding_written_while_an_incident_is_already_open_moves_the_revision_of_the_state() {
    let books = Books::start().await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;
    books
        .sql(
            "INSERT INTO bank_balance_integrity_finding (line_id, entry_key, account_type, amount, \
               line_posting_xid, entry_posting_xid, found_by) \
             SELECT line.line_id, line.entry_key, line.account_type, line.amount, NULL, \
               entry.posting_xid, 'STEP' \
             FROM ledger_line line JOIN ledger_entry entry USING (entry_key) \
             WHERE line.entry_key <> 'top-up-late' ORDER BY line.line_id LIMIT 1; \
             UPDATE bank_balance_checkpoint_state SET eligibility = 'INTEGRITY_FINDING', \
               revision = revision + 1",
        )
        .await;
    let state = "SELECT eligibility || ' ' || revision FROM bank_balance_checkpoint_state";
    let before: String = sqlx::query_scalar(state)
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    books
        .sql(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             VALUES ('top-up-late', 'WALLET', '7', 5), ('top-up-late', 'WALLET', '8', -5)",
        )
        .await;

    books.revise().await;

    assert_eq!(
        books
            .sql_counted(
                "SELECT count(*) FROM bank_balance_integrity_finding WHERE found_by = 'REVISION'"
            )
            .await,
        2
    );
    let after: String = sqlx::query_scalar(state)
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    assert_ne!(after, before);
}

#[tokio::test]
async fn a_line_added_later_whose_finding_is_settled_no_longer_holds_the_day() {
    let books = Books::start().await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;
    books
        .sql(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             VALUES ('top-up-late', 'BANK', '', 5), ('top-up-late', 'WALLET', '7', -5)",
        )
        .await;
    assert_eq!(books.revise().await.days, RevisionBatch::Ran(0));
    books
        .sql(
            "WITH request AS (INSERT INTO bank_balance_checkpoint_request (request_id, staff, \
               action, target, state_revision, reason, digest_version, body_digest, answer) \
               VALUES (gen_random_uuid(), 'operator-kim', 'RECORD_FINDING_EVENTS', 'late', 0, \
                 'checked', 1, 'digest', '{}') RETURNING request_id), \
             batch AS (INSERT INTO bank_balance_integrity_event_batch (request_id, event, \
               explanation, staff, reason) \
               SELECT request_id, 'ACCEPTED_AS_POSTED', 'posted on purpose', 'operator-kim', \
                 'checked' FROM request RETURNING batch_id) \
             INSERT INTO bank_balance_integrity_event (batch_id, finding_id, closes) \
             SELECT batch_id, finding_id, true FROM batch, bank_balance_integrity_finding",
        )
        .await;

    let run = books.revise().await;

    assert_eq!(run.days, RevisionBatch::Ran(3));
    assert_eq!(
        books.days_revised().await,
        [(D1.to_owned(), 1), (D2.to_owned(), 1)]
    );
}

#[tokio::test]
async fn work_of_another_generation_is_not_run_and_is_counted_while_the_current_work_runs() {
    let books = Books::start().await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;
    books.completed(D4).await;
    let late = books.open("top-up-later", "2026-01-13T09:00:00Z", 20).await;
    books.completed("2026-01-14").await;
    late.commit().await.unwrap();
    books.completed("2026-01-15").await;
    assert_eq!(books.works().await.len(), 2);

    books.revise().await;
    books.revise().await;

    assert_eq!(
        books.days_revised().await,
        [(D4.to_owned(), 1), ("2026-01-14".to_owned(), 1)]
    );
    assert!(!books.works().await[0].ended);
    assert_eq!(
        books.gauge("jaypay_bank_balance_revision_work_isolated"),
        "jaypay_bank_balance_revision_work_isolated 1.0"
    );
}

#[tokio::test]
async fn after_an_activation_the_worker_checks_nothing_and_revises_nothing() {
    let books = Books::start().await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;
    books.as_if_checked_by_no_release(&[D3]).await;
    books
        .sql(
            "INSERT INTO bank_balance_checkpoint_activation (generation_id, algorithm_version, \
               head_checkpoint_id, state_revision, observation_ids, drills, activated_by, reason, request_id) \
             SELECT generation_id, algorithm_version, head_checkpoint_id, revision, '{}', \
               'drills of a newer release', 'a-newer-release', 'the checkpoint decides from now on', \
               gen_random_uuid() FROM bank_balance_checkpoint_state",
        )
        .await;

    let run = books.revise().await;

    assert_eq!(
        run,
        RevisionRun {
            checks: RevisionBatch::NotRun,
            days: RevisionBatch::NotRun
        }
    );
    assert_eq!(books.checks().await.len(), 2);
    assert!(books.revisions().await.is_empty());
}

#[tokio::test]
async fn a_new_generation_leaves_the_coverage_of_the_old_one_to_a_person_though_no_work_is_open() {
    let books = Books::start().await;
    books.completed(D1).await;
    books.completed(D2).await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;

    books.completed(D3).await;
    books.revise().await;

    let obligation: (String, Option<String>, Option<String>, Option<String>, bool) =
        sqlx::query_as(
            "SELECT obligation.reason, obligation.first_day::text, obligation.last_day::text, \
               base.day::text, obligation.last_check_id IS NOT NULL \
             FROM bank_balance_coverage_obligation obligation \
             LEFT JOIN bank_balance_observation base ON base.observation_id = obligation.base_observation_id",
        )
        .fetch_one(books.database.pool())
        .await
        .unwrap();
    assert_eq!(
        obligation,
        (
            "ABANDONED_HISTORY".to_owned(),
            Some(D1.to_owned()),
            Some(D2.to_owned()),
            Some(D2.to_owned()),
            true
        )
    );
    assert!(books.works().await.is_empty());
    assert_eq!(books.checks().await.last(), Some(&check(D3, "FIRST", None)));
    assert_eq!(
        books.gauge("jaypay_bank_balance_coverage_abandoned"),
        "jaypay_bank_balance_coverage_abandoned 1.0"
    );
}

#[tokio::test]
async fn a_check_that_fails_at_every_look_leaves_the_work_to_run_and_is_counted() {
    let books = Books::start().await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;
    books.completed(D4).await;
    books.as_if_checked_by_no_release(&[D4]).await;
    let held = books.holding("bank_balance_late_entry_check").await;

    let run = books.revise().await;

    held.rollback().await.unwrap();
    assert_eq!(run.checks, RevisionBatch::Failed);
    assert_eq!(run.days, RevisionBatch::Ran(3));
    assert_eq!(
        books.days_revised().await,
        [(D1.to_owned(), 1), (D2.to_owned(), 1)]
    );
}

#[tokio::test]
async fn a_batch_over_its_time_budget_commits_what_it_finished_and_goes_on_at_the_next_run() {
    let books = Books::revising(RevisionTiming {
        for_at_most: Duration::ZERO,
        ..BALANCE_TIMING.revises
    })
    .await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    books.completed(D3).await;
    late.commit().await.unwrap();
    books.completed(D4).await;

    let first = books.revise().await;
    let second = books.revise().await;

    assert_eq!(first.days, RevisionBatch::Ran(1));
    assert_eq!(second.days, RevisionBatch::Ran(1));
    assert_eq!(
        books.days_revised().await,
        [(D1.to_owned(), 1), (D2.to_owned(), 1)]
    );
}

#[tokio::test]
async fn a_day_that_does_not_finish_within_what_is_left_of_the_batch_is_rolled_back_alone_and_runs_first_at_the_next_run()
 {
    let books = Books::revising(RevisionTiming {
        for_at_most: Duration::from_secs(2),
        ..BALANCE_TIMING.revises
    })
    .await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    books.completed(D3).await;
    late.commit().await.unwrap();
    books.completed(D4).await;
    let mut held = books.database.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM bank_balance_comparison WHERE day = $1::date FOR UPDATE")
        .bind(D2)
        .execute(&mut *held)
        .await
        .unwrap();

    let first = books.revise().await;
    held.rollback().await.unwrap();

    assert_eq!(first.days, RevisionBatch::Ran(1));
    assert_eq!(books.days_revised().await, [(D1.to_owned(), 1)]);
    assert_eq!(books.works().await, [work((D1, D4), D2, 1, 1, false)]);

    let second = books.revise().await;

    assert_eq!(second.days, RevisionBatch::Ran(3));
    assert_eq!(
        books.days_revised().await,
        [(D1.to_owned(), 1), (D2.to_owned(), 1), (D3.to_owned(), 1)]
    );
}

#[tokio::test]
async fn days_of_another_algorithm_start_no_chain_of_the_current_one() {
    let books = Books::start().await;
    books.completed(D1).await;
    books.completed(D2).await;
    books
        .sql(
            "UPDATE bank_balance_observation SET algorithm_version = 0; \
             UPDATE bank_balance_late_entry_check SET algorithm_version = 0",
        )
        .await;

    books.completed(D3).await;

    assert_eq!(books.checks().await.last(), Some(&check(D3, "FIRST", None)));
}

#[tokio::test]
async fn after_a_restore_the_worker_runs_nothing_of_the_old_chain_before_a_comparison() {
    let books = Books::start().await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;
    books.as_if_checked_by_no_release(&[D3]).await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;

    let run = books.revise().await;

    assert_eq!(
        run,
        RevisionRun {
            checks: RevisionBatch::Ran(0),
            days: RevisionBatch::Ran(0)
        }
    );
    assert_eq!(books.checks().await.len(), 2);
    assert!(books.revisions().await.is_empty());
}

#[tokio::test]
async fn checks_works_and_revisions_of_a_wrong_shape_are_refused() {
    let books = Books::start().await;
    books.completed(D1).await;
    let late = books.open("top-up-late", BEFORE_D1, 10).await;
    books.completed(D2).await;
    late.commit().await.unwrap();
    books.completed(D3).await;

    for wrong in [
        "UPDATE bank_balance_late_entry_check SET tail_seen = NULL WHERE result = 'LATE_ENTRY'",
        "UPDATE bank_balance_late_entry_check SET base_observation_id = observation_id WHERE result = 'NO_CHANGE'",
    ] {
        assert!(
            books
                .refused(wrong)
                .await
                .starts_with("bank_balance_late_entry_check_"),
            "{wrong}"
        );
    }
    assert_eq!(
        books
            .refused("UPDATE bank_balance_revision_work SET next_day = first_day - 1")
            .await,
        "bank_balance_revision_work_range_is_in_order"
    );
    assert_eq!(
        books
            .refused("UPDATE bank_balance_revision_work SET ended_at = now()")
            .await,
        "bank_balance_revision_work_ends_by_its_range"
    );
    assert_eq!(
        books
            .refused(
                "UPDATE bank_balance_revision_work SET ended_at = now(), ended_as = 'ABANDONED'"
            )
            .await,
        "bank_balance_revision_work_ends_by_its_range"
    );
    assert_eq!(
        books
            .refused(
                "UPDATE bank_balance_revision_work SET ended_at = now(), next_day = last_day + 1"
            )
            .await,
        "bank_balance_revision_work_ends_by_its_range"
    );
    books.revise().await;
    for delta in [
        "changed_from_the_original",
        "changed_from_the_last_accepted",
    ] {
        assert_eq!(
            books
                .refused(&format!(
                    "UPDATE bank_balance_comparison_revision SET {delta}[2] = NULL"
                ))
                .await,
            "bank_balance_comparison_revision_vectors_are_whole"
        );
    }
    assert_eq!(
        books
            .refused(
                "INSERT INTO bank_balance_comparison_revision (day, number, original_observation_id, \
                   work_id, reason, tail, total, changed_from_the_original, \
                   changed_from_the_last_accepted, read_xmin, observed_at, original_basis) \
                 SELECT '2026-01-11', 9, original_observation_id, work_id, reason, tail, total, \
                   changed_from_the_original, changed_from_the_last_accepted, read_xmin, \
                   observed_at, original_basis \
                 FROM bank_balance_comparison_revision WHERE day = '2026-01-10'"
            )
            .await,
        "bank_balance_comparison_revision_is_of_the_original_of_its_day"
    );
    assert_eq!(
        books
            .refused(
                "UPDATE bank_balance_comparison_revision SET recount_work_id = NULL, work_id = NULL"
            )
            .await,
        "bank_balance_comparison_revision_has_one_work"
    );
    for (wrong, constraint) in [
        (
            "UPDATE bank_balance_accepted_basis SET revision_id = NULL WHERE source = 'LATE_ENTRY'",
            "bank_balance_accepted_basis_has_the_shape_of_its_source",
        ),
        (
            "UPDATE bank_balance_accepted_basis SET number = 2 WHERE source = 'ORIGINAL'",
            "bank_balance_accepted_basis_has_the_shape_of_its_source",
        ),
        (
            "UPDATE bank_balance_accepted_basis SET tail[3] = NULL",
            "bank_balance_accepted_basis_vectors_are_whole",
        ),
        (
            "UPDATE bank_balance_accepted_basis SET day = '2026-01-20' WHERE day = '2026-01-10'",
            "bank_balance_accepted_basis_is_of_the_original_of_its_day",
        ),
    ] {
        assert_eq!(books.refused(wrong).await, constraint, "{wrong}");
    }
}

#[tokio::test]
async fn a_late_entry_for_a_day_with_no_accepted_basis_leaves_its_work_open() {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    books.completed(D1).await;
    books
        .sql(&format!(
            "DELETE FROM bank_balance_accepted_basis WHERE day = '{D1}'"
        ))
        .await;
    books.booked("top-up-late", BEFORE_D1, 15).await;
    books.completed(D2).await;

    books.revise().await;

    assert!(books.revisions().await.is_empty());
    let open: i64 = books
        .sql_counted(&format!(
            "SELECT count(*) FROM bank_balance_revision_work \
             WHERE ended_at IS NULL AND next_day = '{D1}'"
        ))
        .await;
    assert_eq!(open, 1);
}

#[tokio::test]
async fn a_work_stopped_at_a_day_with_no_accepted_basis_lets_a_later_work_go_on() {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    books.completed(D1).await;
    books.completed(D2).await;
    books
        .sql(&format!(
            "DELETE FROM bank_balance_accepted_basis WHERE day = '{D1}'"
        ))
        .await;
    books.booked("late-1", BEFORE_D1, 15).await;
    books.completed(D3).await;
    books.revise().await;
    assert!(books.revisions().await.is_empty());
    books.booked("late-2", BEFORE_D2, 4).await;
    books.completed(D4).await;

    books.revise().await;
    books.revise().await;

    let days: Vec<String> = books
        .days_revised()
        .await
        .into_iter()
        .map(|(day, _)| day)
        .collect();
    assert!(days.contains(&D2.to_owned()), "{days:?}");
    assert!(!days.contains(&D1.to_owned()), "{days:?}");
}

#[tokio::test]
async fn a_work_stopped_at_a_revised_day_without_its_first_basis_lets_a_later_work_go_on() {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    books.completed(D1).await;
    books.completed(D2).await;
    books.booked("late-0", BEFORE_D1, 3).await;
    books.completed(D3).await;
    books.revise().await;
    let revised_before = books.days_revised().await.len();
    assert!(revised_before > 0);
    books
        .sql(&format!(
            "DELETE FROM bank_balance_accepted_basis WHERE day = '{D1}' AND number = 1"
        ))
        .await;
    books.booked("late-1", BEFORE_D1, 15).await;
    books.completed(D4).await;
    books.revise().await;
    assert_eq!(books.days_revised().await.len(), revised_before);
    books.booked("late-2", BEFORE_D2, 4).await;
    books.completed("2026-01-14").await;

    books.revise().await;
    books.revise().await;

    assert!(books.days_revised().await.len() > revised_before);
}

#[derive(Debug, sqlx::FromRow)]
struct Basis {
    number: i32,
    source: String,
    total: Vec<i64>,
    tail: Vec<i64>,
}

fn money(vector: &[i64]) -> i64 {
    vector[..5].iter().sum()
}

impl Books {
    async fn bases(&self, day: &str) -> Vec<Basis> {
        sqlx::query_as(
            "SELECT number, source, total, tail FROM bank_balance_accepted_basis \
             WHERE day = $1::date ORDER BY number",
        )
        .bind(day)
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn lines_added_later(&self, key: &str, amount: i64) {
        self.sql(&format!(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             VALUES ('{key}', 'BANK', '', {amount}), ('{key}', 'WALLET', '7', {opposite})",
            opposite = -amount
        ))
        .await;
    }

    async fn accepted_and_recounted_from(&self, first_day: &str, last_day: &str) -> i64 {
        let request = uuid::Uuid::now_v7();
        self.sql(&format!(
            "INSERT INTO bank_balance_integrity_finding (line_id, entry_key, account_type, amount, \
               line_posting_xid, entry_posting_xid, found_by) \
             SELECT line.line_id, line.entry_key, line.account_type, line.amount, NULL, \
               entry.posting_xid, 'STEP' \
             FROM ledger_line line JOIN ledger_entry entry USING (entry_key) \
             WHERE line.posting_xid IS DISTINCT FROM entry.posting_xid \
               AND NOT EXISTS (SELECT 1 FROM bank_balance_integrity_finding found \
                 WHERE found.line_id = line.line_id); \
             INSERT INTO bank_balance_checkpoint_request (request_id, staff, action, target, \
               state_revision, reason, digest_version, body_digest, answer) \
             VALUES ('{request}', 'operator-kim', 'RECORD_FINDING_EVENTS', 'all', 0, 'checked', 1, \
               'digest', '{{}}'); \
             INSERT INTO bank_balance_integrity_event_batch (request_id, event, explanation, staff, reason) \
             VALUES ('{request}', 'ACCEPTED_AS_POSTED', 'posted on purpose', 'operator-kim', 'checked'); \
             INSERT INTO bank_balance_integrity_event (batch_id, finding_id, closes) \
             SELECT (SELECT max(batch_id) FROM bank_balance_integrity_event_batch), found.finding_id, true \
             FROM bank_balance_integrity_finding found WHERE NOT EXISTS ( \
               SELECT 1 FROM bank_balance_integrity_event event \
               WHERE event.finding_id = found.finding_id AND event.closes); \
             INSERT INTO bank_balance_recount_work (event_batch_id, reason, generation_id, \
               algorithm_version, first_day, last_day, next_day) \
             SELECT (SELECT max(batch_id) FROM bank_balance_integrity_event_batch), 'FINDING_ACCEPTED', \
               original.baseline_generation_id, original.algorithm_version, '{first_day}', '{last_day}', \
               '{first_day}' \
             FROM bank_balance_comparison comparison \
             JOIN bank_balance_observation original ON original.observation_id = comparison.observation_id \
             WHERE comparison.day = '{first_day}'"
        ))
        .await;
        self.sql_counted("SELECT max(work_id) FROM bank_balance_recount_work")
            .await
    }

    async fn recount(&self) -> RecountRun {
        self.balances.recount_days().await.unwrap()
    }

    async fn recount_work(&self) -> (String, i32, i32, bool) {
        sqlx::query_as(
            "SELECT next_day::text, days_inspected, days_revised, ended_at IS NOT NULL \
             FROM bank_balance_recount_work ORDER BY work_id DESC LIMIT 1",
        )
        .fetch_one(self.database.pool())
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn a_late_entry_after_a_recount_is_revised_from_the_recounted_basis() {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    books.completed(D1).await;
    books.lines_added_later("top-up-1", 7).await;
    books.accepted_and_recounted_from(D1, D1).await;

    assert_eq!(
        books.recount().await,
        RecountRun::Inspected { revised: true }
    );

    let bases = books.bases(D1).await;
    assert_eq!(
        bases
            .iter()
            .map(|basis| (basis.number, basis.source.as_str()))
            .collect::<Vec<_>>(),
        [(1, "ORIGINAL"), (2, "RECOUNT")]
    );
    assert_eq!(money(&bases[1].total) - money(&bases[0].total), 7);
    assert_eq!(books.days_revised().await, [(D1.to_owned(), 1)]);
    assert_eq!(books.recount_work().await, (D2.to_owned(), 1, 1, true));
    assert_eq!(books.recount().await, RecountRun::NothingOwed);

    books.booked("top-up-late", BEFORE_D1, 15).await;
    books.completed(D2).await;
    books.revise().await;

    let bases = books.bases(D1).await;
    let last = bases.last().unwrap();
    assert_eq!((last.number, last.source.as_str()), (3, "LATE_ENTRY"));
    assert_eq!(money(&last.total) - money(&bases[0].total), 22);
}

#[tokio::test]
async fn a_recount_that_moves_money_from_the_tail_to_the_closed_part_keeps_its_pair_and_a_later_tail_starts_from_it()
 {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    let twelve = books.open("top-up-12", BEFORE_D1, 400).await;
    books.completed(D1).await;
    twelve.commit().await.unwrap();
    books.completed(D2).await;
    books.revise().await;
    let revised = books.bases(D1).await;
    assert_eq!(revised.last().map(|basis| basis.number), Some(2));
    let revisions = books.revisions().await.len();
    books.lines_added_later("top-up-1", 7).await;
    books.lines_added_later("top-up-12", -7).await;
    books.accepted_and_recounted_from(D1, D1).await;

    assert_eq!(
        books.recount().await,
        RecountRun::Inspected { revised: true }
    );

    let bases = books.bases(D1).await;
    let recounted = bases.last().unwrap();
    assert_eq!(
        (recounted.number, recounted.source.as_str()),
        (3, "RECOUNT")
    );
    assert_eq!(money(&recounted.total), money(&revised[1].total));
    assert_eq!(money(&recounted.tail), money(&revised[1].tail) - 7);
    let all = books.revisions().await;
    assert_eq!(all.len(), revisions + 1);
    assert_eq!(
        money(&all.last().unwrap().changed_from_the_last_accepted),
        0
    );

    books.booked("top-up-late", BEFORE_D1, 8).await;
    books.completed(D3).await;
    books.revise().await;
    books.revise().await;

    let bases = books.bases(D1).await;
    let last = bases.last().unwrap();
    assert_eq!((last.number, last.source.as_str()), (4, "LATE_ENTRY"));
    assert_eq!(money(&last.total) - money(&recounted.total), 8);
}

#[tokio::test]
async fn a_recount_waits_while_a_line_dated_before_its_day_is_unsettled_and_writes_nothing() {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    books.completed(D1).await;
    books.lines_added_later("top-up-1", 7).await;
    books.accepted_and_recounted_from(D1, D1).await;
    books.lines_added_later("top-up-1", 3).await;

    assert_eq!(books.recount().await, RecountRun::Waits);

    assert_eq!(books.bases(D1).await.len(), 1);
    assert_eq!(books.recount_work().await, (D1.to_owned(), 0, 0, false));
}

#[tokio::test]
async fn a_recount_whose_basis_moved_between_its_read_and_its_write_reads_the_day_again() {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    books.completed(D1).await;
    books.lines_added_later("top-up-1", 7).await;
    let work = books.accepted_and_recounted_from(D1, D1).await;
    let mut comparison = books.database.pool().begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'))")
        .execute(&mut *comparison)
        .await
        .unwrap();
    let balances = books.balances.clone();
    let recounting = tokio::spawn(async move { balances.recount_days().await });
    tokio::time::timeout(Duration::from_secs(10), async {
        while books
            .sql_counted(
                "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND NOT granted",
            )
            .await
            == 0
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO bank_balance_accepted_basis (day, number, original_observation_id, total, tail, \
           cut_off, watermark, generation_id, algorithm_version, source, original_basis, read_xmin, \
           recount_work_id) \
         SELECT day, 2, original_observation_id, total, tail, cut_off, watermark, generation_id, \
           algorithm_version, 'RECOUNT', original_basis, read_xmin, {work} \
         FROM bank_balance_accepted_basis WHERE day = '{D1}' AND number = 1"
    )))
    .execute(&mut *comparison)
    .await
    .unwrap();
    comparison.commit().await.unwrap();

    assert_eq!(recounting.await.unwrap().unwrap(), RecountRun::ReadAgain);

    assert_eq!(books.bases(D1).await.len(), 2);
    assert_eq!(books.recount_work().await, (D1.to_owned(), 0, 0, false));
    assert_eq!(
        books.recount().await,
        RecountRun::Inspected { revised: true }
    );
}

#[tokio::test]
async fn a_recount_left_open_by_a_generation_no_longer_trusted_does_not_hold_up_the_recount_of_the_current_one()
 {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    books.completed(D1).await;
    books.lines_added_later("top-up-1", 7).await;
    let left = books.accepted_and_recounted_from(D1, D1).await;
    books
        .sql(&format!(
            "WITH old AS (INSERT INTO bank_balance_generation (incarnation) \
               VALUES (gen_random_uuid()) RETURNING generation_id) \
             UPDATE bank_balance_recount_work SET generation_id = (SELECT generation_id FROM old) \
             WHERE work_id = {left}"
        ))
        .await;
    books.accepted_and_recounted_from(D1, D1).await;

    assert_eq!(
        books.recount().await,
        RecountRun::Inspected { revised: true }
    );

    let bases = books.bases(D1).await;
    assert_eq!(
        bases
            .last()
            .map(|basis| (basis.number, basis.source.as_str())),
        Some((2, "RECOUNT"))
    );
}

#[tokio::test]
async fn a_recount_waits_for_an_incarnation_being_replaced_and_writes_nothing() {
    use sqlx::Connection;
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 1000).await;
    books.completed(D1).await;
    books.lines_added_later("top-up-1", 7).await;
    books.accepted_and_recounted_from(D1, D1).await;
    let mut changer = sqlx::PgConnection::connect_with(
        &(*books.database.pool().connect_options())
            .clone()
            .options([("idle_in_transaction_session_timeout", "0")]),
    )
    .await
    .unwrap();
    let mut changing = changer.begin().await.unwrap();
    sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(&mut *changing)
        .await
        .unwrap();
    let balances = books.balances.clone();
    let recounting = tokio::spawn(async move { balances.recount_days().await });
    tokio::time::timeout(Duration::from_secs(10), async {
        while books
            .sql_counted(
                "SELECT count(*) FROM pg_locks WHERE locktype = 'transactionid' AND NOT granted",
            )
            .await
            == 0
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the recount waits for the incarnation being replaced");
    changing.commit().await.unwrap();

    assert_eq!(recounting.await.unwrap().unwrap(), RecountRun::NothingOwed);
    assert_eq!(books.bases(D1).await.len(), 1);
}

#[path = "bank_balance_revisions/cash_allocation.rs"]
mod cash_allocation;
