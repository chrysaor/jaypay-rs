mod support;

use std::sync::Arc;

use banking_service::COMPANY_BANK_ACCOUNT_NUMBER;
use jaypay_common::metrics::Metrics;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Banking, Notices, Postgres, Reply, TEST_TIMEOUT,
    payout_sender::{Sender, attempts, batch, key_of, wait_for_claims},
    registration, replacement, serve,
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

async fn asked_at(banking: &Banking, instance: &str, body: String) -> (StatusCode, Value) {
    banking
        .send(
            banking
                .client()
                .post(format!("{instance}/banking/account/register"))
                .header("content-type", "application/json")
                .body(body),
        )
        .await
}

async fn registered_at(banking: &Banking, instance: &str, member: &str, number: &str) -> i64 {
    let seen = account_at(banking, instance, member).await.1["changeId"].clone();
    let (status, body) = asked_at(banking, instance, replacement(member, number, &seen)).await;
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
async fn two_instances_answer_the_account_registered_last_and_give_it_the_greatest_number() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    banking.members.answer("2", Reply::member(true));
    let other = another_instance(&banking).await;
    registered_at(&banking, &banking.service, "2", "200-1").await;
    let abandoned = registered_at(&banking, &other, "1", "100-abandoned").await;
    let chosen = registered_at(&banking, &banking.service, "1", "100-chosen").await;
    assert!(chosen > abandoned, "{chosen} {abandoned}");

    for instance in [&banking.service, &other] {
        let (status, body) = account_at(&banking, instance, "1").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["registeredBankAccountId"], chosen.to_string());
        assert_eq!(body["bankAccountNumber"], "100-chosen");
        assert_eq!(body["linkedStatusIsValid"], true);
    }

    let last = registered_at(&banking, &banking.service, "1", "100-last").await;
    assert!(last > chosen, "{last} {chosen}");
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
async fn an_account_registered_again_after_another_is_a_new_registration_that_0_22_0_reads_too() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    banking.members.answer("2", Reply::member(true));
    let other = another_instance(&banking).await;
    registered_at(&banking, &banking.service, "2", "200-1").await;
    let first = registered_at(&banking, &other, "1", "100-first").await;
    let second = registered_at(&banking, &banking.service, "1", "100-second").await;
    assert!(second > first, "{second} {first}");

    let again = registered_at(&banking, &banking.service, "1", "100-first").await;
    let repeated = registered_at(&banking, &other, "1", "100-first").await;

    assert!(again > second, "{again} {second}");
    assert_eq!(repeated, again);
    assert_eq!(stored(&banking, "1").await, (3, 3));
    assert_eq!(read_by_0_22_0(&banking, "1").await, again);
    for instance in [&banking.service, &other] {
        let (_, body) = account_at(&banking, instance, "1").await;
        assert_eq!(body["bankAccountNumber"], "100-first");
        assert_eq!(body["registeredBankAccountId"], again.to_string());
    }
}

async fn read_by_0_22_0(banking: &Banking, member: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT registered_bank_account_id FROM registered_bank_account \
         WHERE membership_id = $1 ORDER BY registered_bank_account_id DESC LIMIT 1",
    )
    .bind(member)
    .fetch_one(banking.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn whatever_instance_registers_an_account_0_22_0_and_this_release_read_the_same_one() {
    let banking = Banking::start().await;
    for member in ["1", "2", "3"] {
        banking.members.answer(member, Reply::member(true));
    }
    let other = another_instance(&banking).await;
    registered_at(&banking, &banking.service, "2", "100-warms-up").await;
    registered_at(&banking, &other, "3", "100-warms-up").await;

    for (instance, number) in [
        (&other, "100-a"),
        (&banking.service, "100-b"),
        (&other, "100-c"),
        (&banking.service, "100-a"),
        (&other, "100-b"),
    ] {
        let registered = registered_at(&banking, instance, "1", number).await;
        assert_eq!(read_by_0_22_0(&banking, "1").await, registered, "{number}");
        for reader in [&banking.service, &other] {
            let (_, now) = account_at(&banking, reader, "1").await;
            assert_eq!(now["registeredBankAccountId"], registered.to_string());
            assert_eq!(now["bankAccountNumber"], number);
        }
    }
    assert_eq!(stored(&banking, "1").await, (5, 5));
}

const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);

async fn stored(banking: &Banking, member: &str) -> (i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM registered_bank_account WHERE membership_id = $1), \
                (SELECT count(*) FROM bank_account_change WHERE membership_id = $1)",
    )
    .bind(member)
    .fetch_one(banking.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn the_current_account_written_with_other_separators_or_spaces_is_answered_as_it_was_stored()
{
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    let first = registered_at(&banking, &banking.service, "1", "110-123").await;
    let (status, same) = banking.replace("1", " 110 123 ").await;
    assert_eq!(status, StatusCode::OK, "{same}");
    assert_eq!(same["registeredBankAccountId"], first.to_string());
    assert_eq!(same["bankAccountNumber"], "110-123");
    assert_eq!(stored(&banking, "1").await, (1, 1));

    let other = registered_at(&banking, &banking.service, "1", "0110-123").await;
    assert_ne!(other, first);
    let (_, kept) = banking.get("/banking/account/1").await;
    assert_eq!(kept["bankAccountNumber"], "0110-123");

    let again = registered_at(&banking, &banking.service, "1", "110123").await;
    assert_ne!(again, first);
    let (_, current) = banking.get("/banking/account/1").await;
    assert_eq!(current["bankAccountNumber"], "110123");
    assert_eq!(stored(&banking, "1").await, (3, 3));
}

#[tokio::test]
async fn an_account_number_with_letters_is_compared_as_it_is_written_and_stored_without_the_spaces_around_it()
 {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    let (status, lettered) = banking.replace("1", "  100-1-pays-late ").await;
    assert_eq!(status, StatusCode::OK, "{lettered}");
    assert_eq!(lettered["bankAccountNumber"], "100-1-pays-late");
    let plain = registered_at(&banking, &banking.service, "1", "1001-pays-late").await;
    assert_ne!(plain.to_string(), lettered["registeredBankAccountId"]);
    assert_eq!(stored(&banking, "1").await, (2, 2));
}

#[tokio::test]
async fn a_registration_gets_a_greater_number_than_every_one_the_member_has() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    for (id, valid) in [(130_i64, true), (170, false)] {
        sqlx::query(ACCOUNT)
            .bind(id)
            .bind("1")
            .bind("KB bank")
            .bind("100-old")
            .bind(valid)
            .execute(banking.database.pool())
            .await
            .unwrap();
    }

    let registered = registered_at(&banking, &banking.service, "1", "100-new").await;

    assert!(registered > 170, "{registered}");
    assert_eq!(read_by_0_22_0(&banking, "1").await, registered);
}

#[tokio::test]
async fn the_company_account_is_refused_however_its_number_is_written() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    for number in ["123-333-9999", "1233339999", " 123 333 9999 "] {
        let (status, refused) = banking.replace("1", number).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{number}: {refused}");
        assert_eq!(refused["error"], "INVALID_BANK_ACCOUNT", "{number}");
    }
    assert_eq!(stored(&banking, "1").await, (0, 0));
}

fn changed_meanwhile(answer: &Value) -> (&str, &Value, &Value) {
    (
        answer["error"].as_str().unwrap_or_default(),
        &answer["changeId"],
        &answer["account"]["bankAccountNumber"],
    )
}

#[tokio::test]
async fn a_change_names_the_change_it_saw_and_one_that_saw_an_older_change_is_refused_with_the_account_of_now()
 {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    let (status, first) = banking
        .post_json("/banking/account/register", &registration("1", "100-a"))
        .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let seen_a = first["changeId"].clone();
    assert!(seen_a.is_i64(), "{first}");
    assert_eq!(
        banking.get("/banking/account/1").await.1["changeId"],
        seen_a
    );

    let to_b = replacement("1", "100-b", &seen_a);
    let (status, second) = banking.post_json("/banking/account/register", &to_b).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    let seen_b = second["changeId"].clone();
    assert!(seen_b.as_i64() > seen_a.as_i64(), "{second}");

    let (status, repeated) = banking.post_json("/banking/account/register", &to_b).await;
    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(repeated, second);
    assert_eq!(stored(&banking, "1").await, (2, 2));

    let (status, third) = banking
        .post_json(
            "/banking/account/register",
            &replacement("1", "100-c", &seen_b),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{third}");
    let seen_c = third["changeId"].clone();

    for stale in [to_b, registration("1", "100-b")] {
        let (status, refused) = banking.post_json("/banking/account/register", &stale).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(
            changed_meanwhile(&refused),
            ("BANK_ACCOUNT_CHANGED", &seen_c, &json!("100-c"))
        );
        assert_eq!(refused["account"], third);
    }
    assert_eq!(stored(&banking, "1").await, (3, 3));
    assert_eq!(banking.get("/banking/account/1").await.1, third);
    assert_eq!(banking.members.told().len(), 4);
}

#[tokio::test]
async fn a_change_that_saw_the_account_before_it_came_back_is_refused_though_the_account_is_the_same()
 {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    let (_, a) = banking.replace("1", "100-a").await;
    banking.replace("1", "100-b").await;
    let (_, back) = banking.replace("1", "100-a").await;
    let (status, refused) = banking
        .post_json(
            "/banking/account/register",
            &replacement("1", "100-c", &a["changeId"]),
        )
        .await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(
        changed_meanwhile(&refused),
        ("BANK_ACCOUNT_CHANGED", &back["changeId"], &json!("100-a"))
    );
    assert_eq!(stored(&banking, "1").await, (3, 3));
}

#[tokio::test]
async fn a_member_of_before_whose_change_has_a_negative_number_or_names_no_usable_account_changes_with_what_it_was_told()
 {
    let banking = Banking::start().await;
    let pool = banking.database.pool();
    for (member, valid) in [("1", true), ("2", false)] {
        banking.members.answer(member, Reply::member(true));
        let id: i64 = 60 + member.parse::<i64>().unwrap();
        sqlx::query(ACCOUNT)
            .bind(id)
            .bind(member)
            .bind("KB bank")
            .bind("100-old")
            .bind(valid)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO bank_account_change (change_id, membership_id, account_after, changed_by, \
             reason_code, reason, service) OVERRIDING SYSTEM VALUE \
             VALUES ($1, $2, $3, 'SYSTEM', 'REGISTERED_BEFORE_THE_CHANGE_RECORDS', 'Of before', 'banking-service')",
        )
        .bind(-id)
        .bind(member)
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
        let (found, account) = banking.get(&format!("/banking/account/{member}")).await;
        if valid {
            assert_eq!(account["changeId"], -id, "{account}");
        } else {
            assert_eq!(found, StatusCode::NOT_FOUND);
        }

        let (status, refused) = banking
            .post_json(
                "/banking/account/register",
                &registration(member, "100-new"),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["changeId"], -id, "{refused}");
        assert_eq!(refused["account"].is_null(), !valid, "{refused}");

        let (status, changed) = banking
            .post_json(
                "/banking/account/register",
                &replacement(member, "100-new", &refused["changeId"]),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{changed}");
        assert!(changed["changeId"].as_i64() > Some(0), "{changed}");
        assert_eq!(stored(&banking, member).await, (2, 2));
    }
}

#[tokio::test]
async fn an_expected_change_that_is_no_whole_number_is_refused_before_anything_is_asked() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    for seen in [json!("1"), json!(1.5), json!(true)] {
        let (status, refused) = banking
            .post_json(
                "/banking/account/register",
                &replacement("1", "100-1", &seen),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{seen}: {refused}");
    }
    assert_eq!(banking.members.asked(), [] as [&str; 0]);
    assert_eq!(stored(&banking, "1").await, (0, 0));
}

#[tokio::test]
async fn two_instances_that_change_one_seen_account_to_two_others_at_once_let_only_the_first_through()
 {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    let other = another_instance(&banking).await;
    let (_, first) = banking.replace("1", "100-a").await;
    let seen = first["changeId"].clone();
    let mut barrier = banking.database.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('1', 292))")
        .execute(&mut *barrier)
        .await
        .unwrap();
    let to_b = asked_at(&banking, &banking.service, replacement("1", "100-b", &seen));
    let to_c = asked_at(&banking, &other, replacement("1", "100-c", &seen));
    let both = async { tokio::join!(to_b, to_c) };
    tokio::pin!(both);
    tokio::select! {
        answers = &mut both => panic!("a change did not wait for the member {answers:?}"),
        waited = tokio::time::timeout(PATIENCE, wait_for_claims(&mut barrier, 2)) => waited.unwrap(),
    }
    barrier.commit().await.unwrap();

    let ((b, answer_b), (c, answer_c)) = tokio::time::timeout(PATIENCE, both).await.unwrap();

    let (won, lost) = if b == StatusCode::OK {
        (&answer_b, &answer_c)
    } else {
        (&answer_c, &answer_b)
    };
    let mut statuses = [b, c];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::CONFLICT],
        "{answer_b} {answer_c}"
    );
    assert_eq!(lost["error"], "BANK_ACCOUNT_CHANGED", "{lost}");
    assert_eq!(lost["account"], *won);
    assert_eq!(stored(&banking, "1").await, (2, 2));
    assert_eq!(banking.get("/banking/account/1").await.1, *won);
}

#[tokio::test]
async fn a_change_that_waited_for_another_reads_what_that_one_committed_whatever_the_database_starts_a_transaction_with()
 {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    let (_, first) = banking.replace("1", "100-a").await;
    sqlx::query("ALTER DATABASE banking SET default_transaction_isolation TO 'repeatable read'")
        .execute(banking.database.pool())
        .await
        .unwrap();
    let other = another_instance(&banking).await;
    let mut earlier = banking.database.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('1', 292))")
        .execute(&mut *earlier)
        .await
        .unwrap();
    let late = asked_at(
        &banking,
        &other,
        replacement("1", "100-c", &first["changeId"]),
    );
    tokio::pin!(late);
    tokio::select! {
        answer = &mut late => panic!("the change did not wait for the member {answer:?}"),
        waited = tokio::time::timeout(PATIENCE, wait_for_claims(&mut earlier, 1)) => waited.unwrap(),
    }
    sqlx::query(ACCOUNT)
        .bind(60_i64)
        .bind("1")
        .bind("KB bank")
        .bind("100-b")
        .bind(true)
        .execute(&mut *earlier)
        .await
        .unwrap();
    sqlx::query(CHANGE)
        .bind("1")
        .bind(60_i64)
        .execute(&mut *earlier)
        .await
        .unwrap();
    earlier.commit().await.unwrap();

    let (status, refused) = tokio::time::timeout(PATIENCE, late).await.unwrap();

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["account"]["bankAccountNumber"], "100-b");
    assert_eq!(stored(&banking, "1").await, (2, 2));
}

#[tokio::test]
async fn a_change_is_dated_after_it_got_the_member_and_not_when_its_request_began() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    let mut earlier = banking.database.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('1', 292))")
        .execute(&mut *earlier)
        .await
        .unwrap();
    let first = registration("1", "100-a");
    let waiting = banking.post_json("/banking/account/register", &first);
    tokio::pin!(waiting);
    tokio::select! {
        answer = &mut waiting => panic!("the change did not wait for the member {answer:?}"),
        waited = tokio::time::timeout(PATIENCE, wait_for_claims(&mut earlier, 1)) => waited.unwrap(),
    }
    let released_at: time::OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *earlier)
        .await
        .unwrap();
    earlier.commit().await.unwrap();

    let (status, changed) = tokio::time::timeout(PATIENCE, waiting).await.unwrap();

    assert_eq!(status, StatusCode::OK, "{changed}");
    let changed_at: time::OffsetDateTime =
        sqlx::query_scalar("SELECT changed_at FROM bank_account_change WHERE membership_id = '1'")
            .fetch_one(banking.database.pool())
            .await
            .unwrap();
    assert!(changed_at > released_at, "{changed_at} {released_at}");
}

#[tokio::test]
async fn a_change_whose_member_could_not_be_confirmed_is_kept_once_and_its_repeat_answers_it() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    let (_, first) = banking.replace("1", "100-a").await;
    let to_b = replacement("1", "100-b", &first["changeId"]);
    banking.members.notices(Notices::TakenThenUnreadable);

    let (status, unconfirmed) = banking.post_json("/banking/account/register", &to_b).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{unconfirmed}");
    assert_eq!(unconfirmed["error"], "MEMBER_NOT_VALID_YET");
    let kept: Vec<(i64, time::OffsetDateTime)> = sqlx::query_as(
        "SELECT change_id, changed_at FROM bank_account_change WHERE membership_id = '1' ORDER BY change_id",
    )
    .fetch_all(banking.database.pool())
    .await
    .unwrap();
    assert_eq!(kept.len(), 2);
    banking.members.notices(Notices::Taken);
    banking.members.answer("1", Reply::member(true));

    let (status, answered) = banking.post_json("/banking/account/register", &to_b).await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["bankAccountNumber"], "100-b");
    assert_eq!(answered["changeId"], kept[1].0);
    let after: Vec<(i64, time::OffsetDateTime)> = sqlx::query_as(
        "SELECT change_id, changed_at FROM bank_account_change WHERE membership_id = '1' ORDER BY change_id",
    )
    .fetch_all(banking.database.pool())
    .await
    .unwrap();
    assert_eq!(after, kept);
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
