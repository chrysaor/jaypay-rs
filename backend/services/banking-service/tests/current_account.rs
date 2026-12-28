mod support;

use std::sync::Arc;

use banking_service::COMPANY_BANK_ACCOUNT_NUMBER;
use jaypay_common::metrics::Metrics;
use reqwest::StatusCode;
use serde_json::Value;
use support::{
    Banking, Postgres, Reply, TEST_TIMEOUT,
    payout_sender::{Sender, attempts, batch, key_of},
    registration, serve,
};

const ACCOUNT: &str = "INSERT INTO registered_bank_account \
    (registered_bank_account_id, membership_id, bank_name, bank_account_number, linked_status_is_valid) \
    VALUES ($1, $2, $3, $4, $5)";
const CHANGE: &str = "INSERT INTO bank_account_change (membership_id, account_before, account_after, changed_by) \
    VALUES ($1, NULL, $2, 'MEMBER')";

async fn another_instance(banking: &Banking) -> String {
    let instance = banking_service::banking(
        banking.postgres.database().await,
        banking.members.start().await,
        banking.bank.clone(),
        Metrics::default(),
        TEST_TIMEOUT,
    )
    .unwrap();
    format!(
        "http://{}",
        serve(banking_service::router(Arc::new(instance))).await
    )
}

async fn registered_at(banking: &Banking, instance: &str, member: &str, number: &str) -> i64 {
    let (status, body) = banking
        .send(
            banking
                .client()
                .post(format!("{instance}/banking/account/register"))
                .header("content-type", "application/json")
                .body(registration(member, number)),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["registeredBankAccountId"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

async fn account_at(banking: &Banking, instance: &str, member: &str) -> (StatusCode, Value) {
    banking
        .send(
            banking
                .client()
                .get(format!("{instance}/banking/account/{member}")),
        )
        .await
}

#[tokio::test]
async fn two_instances_whose_ids_cross_answer_the_account_registered_last() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    banking.members.answer("2", Reply::member(true));
    let other = another_instance(&banking).await;
    registered_at(&banking, &banking.service, "2", "200-1").await;
    let abandoned = registered_at(&banking, &other, "1", "100-abandoned").await;
    let chosen = registered_at(&banking, &banking.service, "1", "100-chosen").await;
    assert!(chosen < abandoned, "{chosen} {abandoned}");

    for instance in [&banking.service, &other] {
        let (status, body) = account_at(&banking, instance, "1").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["registeredBankAccountId"], chosen.to_string());
        assert_eq!(body["bankAccountNumber"], "100-chosen");
        assert_eq!(body["linkedStatusIsValid"], true);
    }

    let last = registered_at(&banking, &banking.service, "1", "100-last").await;
    assert!(last < abandoned, "{last} {abandoned}");
    let (status, history) = banking
        .send(
            banking
                .client()
                .get(format!("{other}/banking/account/1/changes"))
                .header("x-jaypay-staff", "operator-kim"),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let replaced: Vec<(Option<&str>, Option<&str>)> = history["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| {
            (
                change["accountBefore"]["registeredBankAccountId"].as_str(),
                change["accountAfter"]["registeredBankAccountId"].as_str(),
            )
        })
        .collect();
    let (abandoned, chosen, last) = (abandoned.to_string(), chosen.to_string(), last.to_string());
    assert_eq!(
        replaced,
        [
            (Some(chosen.as_str()), Some(last.as_str())),
            (Some(abandoned.as_str()), Some(chosen.as_str())),
            (None, Some(abandoned.as_str())),
        ]
    );
}

#[tokio::test]
async fn an_account_registered_again_after_another_is_the_current_one_when_the_ids_cross() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    banking.members.answer("2", Reply::member(true));
    let other = another_instance(&banking).await;
    registered_at(&banking, &banking.service, "2", "200-1").await;
    let first = registered_at(&banking, &other, "1", "100-first").await;
    let second = registered_at(&banking, &banking.service, "1", "100-second").await;
    assert!(second < first, "{second} {first}");

    let again = registered_at(&banking, &banking.service, "1", "100-first").await;
    let repeated = registered_at(&banking, &other, "1", "100-first").await;

    assert_ne!(again, first);
    assert_eq!(repeated, again);
    for instance in [&banking.service, &other] {
        let (_, body) = account_at(&banking, instance, "1").await;
        assert_eq!(body["bankAccountNumber"], "100-first");
    }
}

#[tokio::test]
async fn an_account_that_is_not_valid_or_is_the_company_account_reads_as_none_and_never_as_the_one_before()
 {
    let banking = Banking::start().await;
    let pool = banking.database.pool();
    for (member, number, valid) in [
        ("1", "100-2", false),
        ("2", COMPANY_BANK_ACCOUNT_NUMBER, true),
    ] {
        banking.members.answer(member, Reply::member(true));
        let before = registered_at(&banking, &banking.service, member, "100-1").await;
        let (status, _) = banking.get(&format!("/banking/account/{member}")).await;
        assert_eq!(status, StatusCode::OK);
        let last = before + 100;
        sqlx::query(ACCOUNT)
            .bind(last)
            .bind(member)
            .bind("KB bank")
            .bind(number)
            .bind(valid)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(CHANGE)
            .bind(member)
            .bind(last)
            .execute(pool)
            .await
            .unwrap();

        let (status, body) = banking.get(&format!("/banking/account/{member}")).await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{member}: {body}");
        assert_eq!(body["error"], "BANK_ACCOUNT_NOT_FOUND");
    }
}

type Change = (
    String,
    Option<i64>,
    i64,
    String,
    Option<String>,
    Option<String>,
);

#[tokio::test]
async fn a_registration_older_than_the_change_records_gets_one_and_what_no_payout_may_use_is_marked()
 {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    let mut connection = database.pool().acquire().await.unwrap();
    postgres
        .migrations()
        .run_to(23, &mut *connection)
        .await
        .unwrap();
    for (id, member, bank, number, valid) in [
        (3_i64, Some("1"), Some("KB bank"), Some("100-3"), true),
        (7, Some("1"), Some("KB bank"), Some("100-7"), true),
        (60, Some("2"), Some("KB bank"), Some("200-60"), true),
        (5, Some("2"), Some("KB bank"), Some("200-5"), true),
        (8, Some("3"), Some("KB bank"), Some("300-8"), true),
        (
            9,
            Some("3"),
            Some("KB bank"),
            Some(COMPANY_BANK_ACCOUNT_NUMBER),
            true,
        ),
        (10, Some("4"), Some("KB bank"), Some("400-10"), true),
        (11, Some("4"), Some("KB bank"), Some("400-11"), false),
        (12, Some("5"), Some(" "), Some("500-12"), true),
        (13, Some("6"), Some("KB bank"), None, true),
        (14, Some("7"), None, Some("700-14"), true),
        (15, Some("8"), Some("KB bank"), Some("\t"), true),
        (16, None, Some("KB bank"), Some("900-16"), true),
    ] {
        sqlx::query(ACCOUNT)
            .bind(id)
            .bind(member)
            .bind(bank)
            .bind(number)
            .bind(valid)
            .execute(&mut *connection)
            .await
            .unwrap();
    }
    sqlx::query(CHANGE)
        .bind("2")
        .bind(5)
        .execute(&mut *connection)
        .await
        .unwrap();
    drop(connection);

    let banking = Banking::start_on(postgres).await;

    let changes: Vec<Change> = sqlx::query_as(
        "SELECT membership_id, account_before, account_after, changed_by, reason_code, service \
         FROM bank_account_change ORDER BY membership_id, change_id",
    )
    .fetch_all(banking.database.pool())
    .await
    .unwrap();
    let system = |member: &str, after: i64| {
        (
            member.to_owned(),
            None,
            after,
            "SYSTEM".to_owned(),
            Some("REGISTERED_BEFORE_THE_CHANGE_RECORDS".to_owned()),
            Some("banking-service".to_owned()),
        )
    };
    assert_eq!(
        changes,
        [
            system("1", 7),
            ("2".to_owned(), None, 5, "MEMBER".to_owned(), None, None),
            system("3", 9),
            system("4", 11),
            system("5", 12),
            system("6", 13),
            system("7", 14),
            system("8", 15),
        ]
    );
    let not_valid: Vec<i64> = sqlx::query_scalar(
        "SELECT registered_bank_account_id FROM registered_bank_account \
         WHERE NOT linked_status_is_valid ORDER BY 1",
    )
    .fetch_all(banking.database.pool())
    .await
    .unwrap();
    assert_eq!(not_valid, [9, 11, 12, 13, 14, 15]);
    for (member, account) in [("1", Some("100-7")), ("2", Some("200-5"))] {
        let (status, body) = banking.get(&format!("/banking/account/{member}")).await;
        assert_eq!(status, StatusCode::OK, "{member}: {body}");
        assert_eq!(body["bankAccountNumber"].as_str(), account);
    }
    for member in ["3", "4", "5", "6", "7", "8"] {
        let (status, body) = banking.get(&format!("/banking/account/{member}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{member}: {body}");
    }
    let sender = Sender::start(&banking).await;
    for (member, bound) in [
        ("1", Some(7)),
        ("2", Some(5)),
        ("3", None),
        ("4", None),
        ("5", None),
        ("6", None),
        ("7", None),
        ("8", None),
    ] {
        let mut payout = batch(5000);
        payout["merchantId"] = member.into();
        let answer = if bound.is_some() {
            StatusCode::ACCEPTED
        } else {
            StatusCode::CONFLICT
        };
        assert_eq!(sender.prepare(&payout).await, answer, "{member}");
        let kept = attempts(&banking).await;
        let account = kept
            .iter()
            .find(|(key, ..)| *key == key_of(&payout))
            .map(|(_, account, _)| *account);
        assert_eq!(account, bound, "{member}");
    }
    let (status, history) = banking
        .send(
            banking
                .client()
                .get(format!("{}/banking/account/1/changes", banking.service))
                .header("x-jaypay-staff", "operator-kim"),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(history["changes"][0]["changedBy"], "SYSTEM");
    assert_eq!(history["changes"][0]["service"], "banking-service");
}

#[tokio::test]
async fn a_registration_that_is_open_while_the_migration_runs_stays_the_current_account() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    let mut connection = database.pool().acquire().await.unwrap();
    postgres
        .migrations()
        .run_to(23, &mut *connection)
        .await
        .unwrap();
    sqlx::query(ACCOUNT)
        .bind(3_i64)
        .bind(Some("1"))
        .bind(Some("KB bank"))
        .bind(Some("100-3"))
        .bind(true)
        .execute(&mut *connection)
        .await
        .unwrap();
    let mut registration = database.pool().begin().await.unwrap();
    sqlx::query(ACCOUNT)
        .bind(60_i64)
        .bind(Some("1"))
        .bind(Some("KB bank"))
        .bind(Some("100-60"))
        .bind(true)
        .execute(&mut *registration)
        .await
        .unwrap();
    sqlx::query(CHANGE)
        .bind("1")
        .bind(60)
        .execute(&mut *registration)
        .await
        .unwrap();

    let migrated = postgres.migrations().run_to(24, &mut *connection).await;
    registration.commit().await.unwrap();

    assert!(migrated.is_ok(), "{migrated:?}");
    drop(connection);
    let banking = Banking::start_on(postgres).await;
    let (status, body) = banking.get("/banking/account/1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["bankAccountNumber"], "100-60");
    let named: Vec<i64> =
        sqlx::query_scalar("SELECT account_after FROM bank_account_change ORDER BY change_id")
            .fetch_all(banking.database.pool())
            .await
            .unwrap();
    assert_eq!(named, [3, 60]);
}
