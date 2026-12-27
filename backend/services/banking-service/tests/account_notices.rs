mod support;

use std::time::Duration;

use banking_service::{
    ACCOUNT_NOTICES, COMPANY_BANK_ACCOUNT_NUMBER,
    adapter::{
        account_notices::{AccountNotices, JOB, Pace},
        membership::MembershipService,
    },
    failpoints::REGISTER_AFTER_STORE,
};
use jaypay_common::{
    jobs::{self, Admitted, Every, StartedBy},
    metrics::Metrics,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Banking, Notices, Postgres, Reply, TEST_TIMEOUT, logged, registration};
use tokio::time::sleep;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const ONCE_A_DAY: Pace = Pace {
    every: Every {
        period: DAY,
        offset: Duration::ZERO,
    },
    at_once: 1,
    ..ACCOUNT_NOTICES
};

fn worker(banking: &Banking) -> AccountNotices<MembershipService> {
    banking_service::account_notices(
        &banking.database,
        banking.membership.clone(),
        Metrics::default(),
        TEST_TIMEOUT,
        ONCE_A_DAY,
    )
    .unwrap()
}

async fn runs(banking: &Banking) -> Vec<Value> {
    sqlx::query_scalar(
        "SELECT jsonb_build_object('result', result, 'done', done, 'failure', failure, 'by', started_by) \
         FROM scheduled_job_run WHERE job_name = $1 ORDER BY run_id",
    )
    .bind(JOB)
    .fetch_all(banking.database.pool())
    .await
    .unwrap()
}

async fn a_day_goes_by(banking: &Banking) {
    sqlx::query(
        "UPDATE scheduled_job_run SET slot_start = slot_start - interval '1 day', \
             started_at = started_at - interval '1 day', moved_at = moved_at - interval '1 day', \
             ended_at = ended_at - interval '1 day'",
    )
    .execute(banking.database.pool())
    .await
    .unwrap();
}

async fn register(banking: &Banking, member: &str, account: &str) -> StatusCode {
    banking
        .post_json("/banking/account/register", &registration(member, account))
        .await
        .0
}

async fn stored_by_hand(banking: &Banking, id: i64, member: &str, valid: bool, ago: &str) {
    sqlx::query(
        "INSERT INTO registered_bank_account (registered_bank_account_id, membership_id, bank_name, \
         bank_account_number, linked_status_is_valid, aggregate_identifier) \
         VALUES ($1, $2, 'KB bank', $3, $4, gen_random_uuid()::text)",
    )
    .bind(id)
    .bind(member)
    .bind(format!("900-{id}"))
    .bind(valid)
    .execute(banking.database.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO bank_account_change (membership_id, account_after, changed_by, changed_at) \
         VALUES ($1, $2, 'MEMBER', clock_timestamp() - $3::text::interval)",
    )
    .bind(member)
    .bind(id)
    .bind(ago)
    .execute(banking.database.pool())
    .await
    .unwrap();
}

async fn waiting_for_a_lock(banking: &Banking) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() \
         AND wait_event_type = 'Lock' AND pid <> pg_backend_pid()",
    )
    .fetch_one(banking.database.pool())
    .await
    .unwrap()
}

fn done(told: i64) -> Value {
    json!({ "result": "DONE", "done": told, "failure": null, "by": "TIMER" })
}

#[test]
fn the_job_tells_every_ten_minutes_of_the_registrations_of_the_last_day() {
    assert_eq!(JOB, "tell-of-confirmed-bank-accounts");
    assert_eq!(
        ACCOUNT_NOTICES.every,
        Every {
            period: Duration::from_secs(600),
            offset: Duration::ZERO,
        }
    );
    assert_eq!(ACCOUNT_NOTICES.of_the_last, DAY);
    assert!(ACCOUNT_NOTICES.lease < ACCOUNT_NOTICES.every.period);
}

#[tokio::test]
async fn a_registration_whose_process_died_after_the_store_makes_the_member_valid_once_the_service_started_again()
 {
    let banking = Banking::start().await;
    banking.members.answer("3", Reply::member(false));
    fail_parallel::cfg(banking.failpoints.clone(), REGISTER_AFTER_STORE, "panic").unwrap();
    let dead = banking
        .client()
        .post(format!("{}/banking/account/register", banking.service))
        .header("content-type", "application/json")
        .body(registration("3", "100-3"))
        .send()
        .await
        .ok()
        .map(|answer| answer.status());
    fail_parallel::remove(banking.failpoints.clone(), REGISTER_AFTER_STORE);
    let left_by_the_dead = (
        banking
            .rows("SELECT membership_id FROM registered_bank_account")
            .await,
        banking.members.told(),
        banking.members.is_valid("3"),
    );

    let started_again = worker(&banking);
    let admitted = jobs::look(banking.database.pool(), &started_again)
        .await
        .unwrap();

    assert_ne!(dead, Some(StatusCode::OK));
    assert_eq!(left_by_the_dead, (vec!["3".to_owned()], vec![], false));
    assert_eq!(admitted, Admitted::Began(StartedBy::Timer));
    assert_eq!(banking.members.told(), ["3"]);
    assert!(banking.members.is_valid("3"));
    assert_eq!(runs(&banking).await, [done(1)]);
    assert_eq!(register(&banking, "3", "100-3").await, StatusCode::OK);
    assert_eq!(
        banking
            .rows("SELECT membership_id FROM registered_bank_account")
            .await,
        ["3"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_instances_that_look_at_the_same_moment_run_the_slot_once_and_the_member_is_valid() {
    let banking = Banking::start().await;
    for member in ["3", "4", "5"] {
        banking.members.answer(member, Reply::member(false));
        stored_by_hand(&banking, member.parse().unwrap(), member, true, "1 hour").await;
    }
    let (first, second) = (worker(&banking), worker(&banking));
    let pool = banking.database.pool();
    let mut held = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM scheduled_job WHERE job_name = $1 FOR UPDATE")
        .bind(JOB)
        .execute(&mut *held)
        .await
        .unwrap();
    let looks = (
        tokio::spawn({
            let pool = pool.clone();
            async move { jobs::look(&pool, &first).await }
        }),
        tokio::spawn({
            let pool = pool.clone();
            async move { jobs::look(&pool, &second).await }
        }),
    );
    while waiting_for_a_lock(&banking).await < 2 {
        assert!(
            !looks.0.is_finished() && !looks.1.is_finished(),
            "an instance ended before both waited for the row of the job"
        );
        sleep(Duration::from_millis(5)).await;
    }

    held.rollback().await.unwrap();
    let mut admitted = [
        looks.0.await.unwrap().unwrap(),
        looks.1.await.unwrap().unwrap(),
    ];
    admitted.sort_by_key(|admitted| !matches!(admitted, Admitted::Began(_)));

    assert_eq!(admitted[0], Admitted::Began(StartedBy::Timer));
    assert!(
        matches!(admitted[1], Admitted::GoesOn | Admitted::Rests),
        "{admitted:?}"
    );
    assert_eq!(runs(&banking).await, [done(3)]);
    let mut told = banking.members.told();
    told.sort();
    assert_eq!(told, ["3", "4", "5"]);
    assert!(
        ["3", "4", "5"]
            .iter()
            .all(|member| banking.members.is_valid(member))
    );
}

#[tokio::test]
async fn a_notice_that_fails_ends_the_run_failed_and_the_run_of_the_next_slot_tells_again() {
    let banking = Banking::start().await;
    banking.members.answer("3", Reply::member(false));
    banking.members.answer("4", Reply::member(false));
    banking.members.notices(Notices::Refused);
    assert_eq!(
        register(&banking, "3", "100-3").await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    stored_by_hand(&banking, 900, "4", true, "23 hours").await;
    let job = worker(&banking);

    let (looked, log) = logged(jobs::look(banking.database.pool(), &job)).await;
    let after_the_refusals = (runs(&banking).await, banking.members.is_valid("3"));
    banking.members.notices(Notices::TakenWithoutAnAnswer);
    a_day_goes_by(&banking).await;
    jobs::look(banking.database.pool(), &job).await.unwrap();
    let after_the_lost_answers = (banking.members.is_valid("3"), banking.members.is_valid("4"));
    banking.members.notices(Notices::Taken);
    a_day_goes_by(&banking).await;
    jobs::look(banking.database.pool(), &job).await.unwrap();

    looked.unwrap();
    let failed = |told: i64| {
        json!({
            "result": "FAILED", "done": told, "by": "TIMER",
            "failure": "membership-service did not take the notice of 2 members, and the run of the next slot tells again",
        })
    };
    assert_eq!(after_the_refusals, (vec![failed(0)], false));
    let log = log.text();
    assert!(
        log.contains("WARN") && log.contains("did not take the notice"),
        "{log}"
    );
    assert!(!log.contains("100-3"), "{log}");
    assert_eq!(after_the_lost_answers, (true, true));
    assert_eq!(runs(&banking).await, [failed(0), failed(0), done(2)]);
    assert_eq!(register(&banking, "3", "100-3").await, StatusCode::OK);
}

#[tokio::test]
async fn only_a_member_whose_current_account_is_valid_and_was_registered_in_the_last_day_is_told() {
    let banking = Banking::start().await;
    for member in ["3", "4", "5", "6", "7"] {
        banking.members.answer(member, Reply::member(false));
    }
    stored_by_hand(&banking, 30, "3", true, "25 hours").await;
    stored_by_hand(&banking, 40, "4", false, "1 hour").await;
    stored_by_hand(&banking, 50, "5", true, "2 hours").await;
    stored_by_hand(&banking, 51, "5", false, "1 hour").await;
    stored_by_hand(&banking, 60, "6", false, "2 hours").await;
    stored_by_hand(&banking, 61, "6", true, "1 hour").await;
    stored_by_hand(&banking, 70, "7", true, "23 hours").await;
    stored_by_hand(&banking, 71, "7", true, "1 minute").await;

    jobs::look(banking.database.pool(), &worker(&banking))
        .await
        .unwrap();

    assert_eq!(banking.members.told(), ["6", "7"]);
    assert_eq!(runs(&banking).await, [done(2)]);
    for (member, valid) in [
        ("3", false),
        ("4", false),
        ("5", false),
        ("6", true),
        ("7", true),
    ] {
        assert_eq!(banking.members.is_valid(member), valid, "{member}");
    }
}

#[tokio::test]
async fn a_membership_service_of_0_22_0_that_knows_no_notice_is_logged_and_the_run_ends_done() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    banking.members.notices(Notices::UnknownAsIn0_22_0);
    assert_eq!(register(&banking, "1", "100-1").await, StatusCode::OK);

    let (looked, log) = logged(jobs::look(banking.database.pool(), &worker(&banking))).await;

    looked.unwrap();
    assert_eq!(runs(&banking).await, [done(0)]);
    let log = log.text();
    assert!(
        log.contains("WARN") && log.contains("membership-service knows no member or no notice"),
        "{log}"
    );
}

#[tokio::test]
async fn a_membership_service_that_does_not_answer_ends_the_run_at_the_first_member() {
    let banking = Banking::start().await;
    for member in ["3", "4"] {
        banking
            .members
            .answer(member, Reply::member(false).late(Duration::from_secs(3)));
        stored_by_hand(&banking, member.parse().unwrap(), member, true, "1 hour").await;
    }
    banking.members.notices(Notices::Late);

    jobs::look(banking.database.pool(), &worker(&banking))
        .await
        .unwrap();

    assert_eq!(banking.members.told(), ["3"]);
    assert_eq!(
        runs(&banking).await,
        [json!({
            "result": "FAILED", "done": 0, "by": "TIMER",
            "failure": "membership-service did not answer a notice, and the run of the next slot tells again",
        })]
    );
}

#[tokio::test]
async fn staff_read_the_job_among_the_scheduled_jobs_of_the_service() {
    let banking = Banking::start().await;

    let (status, answer) = banking
        .send(
            banking
                .client()
                .get(format!("{}/banking/jobs", banking.service))
                .header("x-jaypay-staff", "operator-kim"),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    let names: Vec<_> = answer["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|job| job["name"].clone())
        .collect();
    assert_eq!(names, [JOB]);
}

#[tokio::test]
async fn the_account_registered_last_decides_who_is_told_and_not_the_greatest_id() {
    let banking = Banking::start().await;
    for member in ["3", "4", "5"] {
        banking.members.answer(member, Reply::member(false));
    }
    stored_by_hand(&banking, 60, "3", true, "2 hours").await;
    stored_by_hand(&banking, 5, "3", true, "1 hour").await;
    stored_by_hand(&banking, 70, "4", true, "2 hours").await;
    stored_by_hand(&banking, 6, "4", false, "1 hour").await;
    stored_by_hand(&banking, 7, "5", true, "1 hour").await;
    sqlx::query(
        "UPDATE registered_bank_account SET bank_account_number = $1 \
         WHERE registered_bank_account_id = 7",
    )
    .bind(COMPANY_BANK_ACCOUNT_NUMBER)
    .execute(banking.database.pool())
    .await
    .unwrap();

    jobs::look(banking.database.pool(), &worker(&banking))
        .await
        .unwrap();

    assert_eq!(banking.members.told(), ["3"]);
    assert_eq!(runs(&banking).await, [done(1)]);
}

#[tokio::test]
async fn a_member_whose_change_the_migration_wrote_is_not_told() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    let mut connection = database.pool().acquire().await.unwrap();
    postgres
        .migrations()
        .run_to(23, &mut *connection)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO registered_bank_account (registered_bank_account_id, membership_id, bank_name, \
         bank_account_number, linked_status_is_valid) VALUES (3, '3', 'KB bank', '100-3', true)",
    )
    .execute(&mut *connection)
    .await
    .unwrap();
    drop(connection);
    let banking = Banking::start_on(postgres).await;
    banking.members.answer("3", Reply::member(false));

    jobs::look(banking.database.pool(), &worker(&banking))
        .await
        .unwrap();

    assert_eq!(
        banking
            .rows("SELECT reason_code FROM bank_account_change")
            .await,
        ["REGISTERED_BEFORE_THE_CHANGE_RECORDS"]
    );
    assert!(banking.members.told().is_empty());
    assert!(!banking.members.is_valid("3"));
}

#[tokio::test]
async fn slow_answers_to_one_batch_do_not_outlast_the_lease_and_every_member_is_told_once() {
    let banking = Banking::start().await;
    let members = ["3", "4", "5", "6", "7", "8"];
    for member in members {
        banking.members.answer(member, Reply::member(false));
        stored_by_hand(&banking, member.parse().unwrap(), member, true, "1 hour").await;
    }
    banking.members.notices(Notices::Slow);
    let job = banking_service::account_notices(
        &banking.database,
        banking.membership.clone(),
        Metrics::default(),
        TEST_TIMEOUT,
        Pace {
            at_once: 100,
            lease: TEST_TIMEOUT * 2,
            ..ONCE_A_DAY
        },
    )
    .unwrap();

    jobs::look(banking.database.pool(), &job).await.unwrap();

    assert_eq!(runs(&banking).await, [done(6)]);
    assert_eq!(banking.members.told(), members);
}
