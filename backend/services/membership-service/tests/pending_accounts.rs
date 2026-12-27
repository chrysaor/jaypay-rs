mod support;

use std::time::Duration;

use axum::http::Method;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Keycloak, Membership, Reply, STAFF, TEST_TIMEOUT, sign_up};

const ATTEMPTS: i32 = 5;
const CHECK_AGAIN: &str = r#"{"reasonCode":"CONFIRMED_WITH_THE_OTHER_SIDE","reason":"Checked in Keycloak","reference":"ticket-7"}"#;

async fn check_what_is_pending(service: &Membership) -> usize {
    sqlx::query(
        "UPDATE membership SET account_pending_since = account_pending_since - interval '1 minute' \
         WHERE account_state = 'PENDING'",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
    service
        .memberships
        .check_pending_accounts(Duration::ZERO, ATTEMPTS)
        .await
        .unwrap()
}

async fn leave_pending(service: &Membership, name: &str, email: &str) -> i64 {
    service.keycloak.answer(|script| {
        script.create = Reply::with(201, "").late(TEST_TIMEOUT + Duration::from_millis(500));
        script.lookup = Reply::with(500, "");
    });
    let (status, answer) = service
        .post_json("/memberships", &sign_up(name, email, "Seoul", false))
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    let id: i64 = sqlx::query_scalar("SELECT max(membership_id) FROM membership")
        .fetch_one(service.database.pool())
        .await
        .unwrap();
    service.keycloak.answer(|script| {
        script.create = Reply::with(201, "");
    });
    id
}

async fn pending(service: &Membership) -> Vec<Value> {
    let (status, listed) = service.get_as_staff("/memberships/pending-accounts").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    listed["pendingAccounts"].as_array().unwrap().clone()
}

async fn actions(service: &Membership, id: i64) -> Vec<(String, String, String, Option<String>)> {
    sqlx::query_as(
        "SELECT action, outcome, acted_by, staff FROM member_account_action \
         WHERE membership_id = $1 ORDER BY action_id",
    )
    .bind(id)
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

async fn undone(service: &Membership, id: i64) -> Vec<(String, Option<String>)> {
    sqlx::query_as(
        "SELECT changed_by, reason_code FROM membership_change \
         WHERE membership_id = $1 AND value_after IS NULL AND field = 'NAME'",
    )
    .bind(id)
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_sign_up_stopped_between_the_member_row_and_the_account_reads_pending_until_the_account_is_made()
 {
    let service = Membership::start().await;
    service.keycloak.answer(|script| {
        script.create = Reply::with(201, "").late(Duration::from_millis(700));
    });
    let signing_up = {
        let client = service.client().clone();
        let url = format!("{}/memberships", service.service);
        tokio::spawn(async move {
            client
                .post(url)
                .header("content-type", "application/json")
                .body(sign_up("Kim", "kim@example.com", "Seoul", false))
                .send()
                .await
                .unwrap()
                .status()
        })
    };
    while service.keycloak.calls_to(Method::POST, "/users").is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert_eq!(service.account_state(1).await.as_deref(), Some("PENDING"));
    let listed = pending(&service).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["membershipId"], "1");
    assert_eq!(listed[0]["checks"], 0);
    assert_eq!(listed[0]["givenUp"], false);
    assert!(listed[0]["pendingSince"].is_string());

    assert_eq!(signing_up.await.unwrap(), StatusCode::OK);
    assert_eq!(service.account_state(1).await.as_deref(), Some("CREATED"));
    assert!(pending(&service).await.is_empty());
}

#[tokio::test]
async fn the_check_completes_a_pending_member_whose_account_exists_and_undoes_one_without_it() {
    let service = Membership::start().await;
    let kim = leave_pending(&service, "Kim", "kim@example.com").await;
    let lee = leave_pending(&service, "Lee", "lee@example.com").await;
    assert_eq!(pending(&service).await.len(), 2);

    service.keycloak.answer(|script| {
        script.lookup = Reply::with(
            200,
            Keycloak::has_account(&kim.to_string(), "kim@example.com"),
        );
    });
    let given_up = check_what_is_pending(&service).await;
    assert_eq!(given_up, 0);
    assert_eq!(service.account_state(kim).await.as_deref(), Some("CREATED"));
    assert_eq!(
        actions(&service, kim).await,
        vec![(
            "CHECK".to_owned(),
            "ACCOUNT_CREATED".to_owned(),
            "SYSTEM".to_owned(),
            None
        )]
    );

    service
        .keycloak
        .answer(|script| script.lookup = Reply::with(200, "[]"));
    check_what_is_pending(&service).await;
    assert!(service.stored(lee).await.is_none());
    assert_eq!(
        undone(&service, lee).await,
        vec![("SYSTEM".to_owned(), Some("SIGN_UP_UNDONE".to_owned()))]
    );
    assert_eq!(
        actions(&service, lee).await,
        vec![(
            "CHECK".to_owned(),
            "ACCOUNT_MISSING".to_owned(),
            "SYSTEM".to_owned(),
            None
        )]
    );
    assert!(pending(&service).await.is_empty());
}

#[tokio::test]
async fn the_check_waits_for_a_sign_up_that_may_still_run_and_gives_up_after_its_attempts() {
    let service = Membership::start().await;
    let park = leave_pending(&service, "Park", "park@example.com").await;

    service
        .memberships
        .check_pending_accounts(Duration::from_secs(600), ATTEMPTS)
        .await
        .unwrap();
    assert!(actions(&service, park).await.is_empty());

    let mut given_up = 0;
    for _ in 0..ATTEMPTS + 1 {
        given_up = check_what_is_pending(&service).await;
    }
    assert_eq!(given_up, 1);
    assert_eq!(actions(&service, park).await.len(), ATTEMPTS as usize);
    let listed = pending(&service).await;
    assert_eq!(listed[0]["checks"], ATTEMPTS);
    assert_eq!(listed[0]["givenUp"], true);
    assert_eq!(
        service.account_state(park).await.as_deref(),
        Some("PENDING")
    );
}

#[tokio::test]
async fn staff_checks_a_pending_member_again_with_a_reason_and_only_staff_may() {
    let service = Membership::start().await;
    let park = leave_pending(&service, "Park", "park@example.com").await;
    let choi = leave_pending(&service, "Choi", "choi@example.com").await;
    let path = |id: i64| format!("/memberships/pending-accounts/{id}/check-again");

    let (status, _) = service.post_json(&path(park), CHECK_AGAIN).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, answer) = service.post_as_staff(&path(park), CHECK_AGAIN).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(answer["error"], "ACCOUNTS_NOT_AVAILABLE");

    service.keycloak.answer(|script| {
        script.lookup = Reply::with(
            200,
            Keycloak::has_account(&park.to_string(), "park@example.com"),
        );
    });
    let (status, answer) = service.post_as_staff(&path(park), CHECK_AGAIN).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["membershipId"], park.to_string());
    assert_eq!(answer["outcome"], "ACCOUNT_CREATED");
    assert_eq!(
        service.account_state(park).await.as_deref(),
        Some("CREATED")
    );
    assert_eq!(
        actions(&service, park).await,
        vec![
            (
                "CHECK_AGAIN".to_owned(),
                "NOT_ANSWERED".to_owned(),
                "STAFF".to_owned(),
                Some(STAFF.to_owned())
            ),
            (
                "CHECK_AGAIN".to_owned(),
                "ACCOUNT_CREATED".to_owned(),
                "STAFF".to_owned(),
                Some(STAFF.to_owned())
            ),
        ]
    );
    let (status, answer) = service.post_as_staff(&path(park), CHECK_AGAIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    assert_eq!(answer["error"], "PENDING_ACCOUNT_NOT_FOUND");

    service
        .keycloak
        .answer(|script| script.lookup = Reply::with(200, "[]"));
    let (status, answer) = service.post_as_staff(&path(choi), CHECK_AGAIN).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "SIGN_UP_UNDONE");
    assert!(service.stored(choi).await.is_none());
    assert_eq!(
        undone(&service, choi).await,
        vec![(
            "STAFF".to_owned(),
            Some("CONFIRMED_WITH_THE_OTHER_SIDE".to_owned())
        )]
    );
}

async fn resumed(
    service: &Membership,
    id: i64,
) -> Vec<(
    String,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
)> {
    sqlx::query_as(
        "SELECT field, value_before, value_after, changed_by, reason_code FROM membership_change \
         WHERE membership_id = $1 AND reason_code = 'SIGN_UP_AGAIN' ORDER BY change_id",
    )
    .bind(id)
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

async fn ids(service: &Membership) -> Vec<i64> {
    sqlx::query_scalar("SELECT membership_id FROM membership ORDER BY membership_id")
        .fetch_all(service.database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn the_same_email_signing_up_again_goes_on_with_the_pending_member_and_its_new_values() {
    let service = Membership::start().await;
    let kim = leave_pending(&service, "Kim", "kim@example.com").await;
    service
        .keycloak
        .answer(|script| script.lookup = Reply::with(500, ""));
    for _ in 0..2 {
        check_what_is_pending(&service).await;
    }
    assert_eq!(pending(&service).await[0]["checks"], 2);
    let first_since = pending(&service).await[0]["pendingSince"].clone();

    service.keycloak.answer(|script| {
        script.create = Reply::with(201, "").late(TEST_TIMEOUT + Duration::from_millis(500));
    });
    let (status, answer) = service
        .post_json_from_the_site(
            "/memberships",
            &sign_up("Kim Minji", "KIM@example.com", "Busan", false),
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(ids(&service).await, vec![kim]);
    let listed = pending(&service).await;
    assert_eq!(listed[0]["membershipId"], kim.to_string());
    assert_eq!(listed[0]["checks"], 0);
    assert_ne!(listed[0]["pendingSince"], first_since);
    let stored = service.stored(kim).await.unwrap();
    assert_eq!(stored.name.as_deref(), Some("Kim Minji"));
    assert_eq!(stored.address.as_deref(), Some("Busan"));
    let created = service.keycloak.calls_to(Method::POST, "/users");
    assert_eq!(created.len(), 2);
    assert_eq!(
        created[1].json()["attributes"]["membership_id"][0],
        kim.to_string()
    );
    assert_eq!(created[1].json()["firstName"], "Kim Minji");

    service
        .keycloak
        .answer(|script| script.create = Reply::with(201, ""));
    let (status, answer) = service
        .post_json_from_the_site(
            "/memberships",
            &sign_up("Kim Minji", "kim@example.com", "Busan", false),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["membershipId"], kim.to_string());
    assert_eq!(ids(&service).await, vec![kim]);
    assert_eq!(service.account_state(kim).await.as_deref(), Some("CREATED"));
    let sealed = |value: Option<String>| value.map(|_| "sealed".to_owned());
    let changed: Vec<_> = resumed(&service, kim)
        .await
        .into_iter()
        .map(|(field, before, after, by, code)| match field.as_str() {
            "EMAIL" => (field, sealed(before), sealed(after), by, code),
            _ => (field, before, after, by, code),
        })
        .collect();
    let again = |field: &str, before: &str, after: &str| {
        (
            field.to_owned(),
            Some(before.to_owned()),
            Some(after.to_owned()),
            "MEMBER".to_owned(),
            Some("SIGN_UP_AGAIN".to_owned()),
        )
    };
    assert_eq!(
        changed,
        vec![
            again("NAME", "Kim", "Kim Minji"),
            again("EMAIL", "sealed", "sealed"),
            again("ADDRESS", "Seoul", "Busan"),
            again("EMAIL", "sealed", "sealed"),
        ]
    );
    let resumes: Vec<_> = actions(&service, kim)
        .await
        .into_iter()
        .filter(|(action, ..)| action == "SIGN_UP_AGAIN")
        .collect();
    assert_eq!(
        resumes,
        vec![
            (
                "SIGN_UP_AGAIN".to_owned(),
                "SIGN_UP_RESUMED".to_owned(),
                "MEMBER".to_owned(),
                None
            ),
            (
                "SIGN_UP_AGAIN".to_owned(),
                "SIGN_UP_RESUMED".to_owned(),
                "MEMBER".to_owned(),
                None
            ),
        ]
    );
}

#[tokio::test]
async fn signing_up_again_takes_over_the_account_the_stopped_sign_up_made() {
    let service = Membership::start().await;
    let lee = leave_pending(&service, "Lee", "lee@example.com").await;
    service.keycloak.answer(|script| {
        script.create = Reply::with(409, r#"{"errorMessage":"User exists with same email"}"#);
        script.lookup = Reply::with(
            200,
            Keycloak::has_account(&lee.to_string(), "lee@example.com"),
        );
    });

    let body = sign_up("Lee Jun", "lee@example.com", "Incheon", false);
    let (status, answer) = service.post_json_from_the_site("/memberships", &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["membershipId"], lee.to_string());
    assert_eq!(service.account_state(lee).await.as_deref(), Some("CREATED"));
    let account = format!("/users/user-{lee}");
    let changed = service.keycloak.calls_to(Method::PUT, &account);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].json()["firstName"], "Lee Jun");
    assert_eq!(
        changed[0].json()["attributes"]["membership_id"][0],
        lee.to_string()
    );
    let password: Value = serde_json::from_str(&body).unwrap();
    let reset = service
        .keycloak
        .calls_to(Method::PUT, &format!("{account}/reset-password"));
    assert_eq!(reset.len(), 1);
    assert_eq!(reset[0].json()["value"], password["password"]);
    assert_eq!(reset[0].json()["temporary"], false);
    let stored: Vec<String> = sqlx::query_scalar(
        "SELECT coalesce(value_before, '') || coalesce(value_after, '') FROM membership_change",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap();
    assert!(
        stored
            .iter()
            .all(|value| !value.contains(password["password"].as_str().unwrap()))
    );
    assert_eq!(
        actions(&service, lee).await,
        vec![
            (
                "SIGN_UP_AGAIN".to_owned(),
                "SIGN_UP_RESUMED".to_owned(),
                "MEMBER".to_owned(),
                None
            ),
            (
                "SIGN_UP_AGAIN".to_owned(),
                "ACCOUNT_EXISTED".to_owned(),
                "MEMBER".to_owned(),
                None
            ),
        ]
    );
}

#[tokio::test]
async fn an_email_of_a_member_whose_account_is_made_is_refused_and_left_as_it_is() {
    let service = Membership::start().await;
    let (status, answer) = service
        .post_json_from_the_site(
            "/memberships",
            &sign_up("Choi", "choi@example.com", "Seoul", false),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let choi: i64 = answer["membershipId"].as_str().unwrap().parse().unwrap();
    service
        .keycloak
        .answer(|script| script.create = Reply::with(409, ""));

    let (status, answer) = service
        .post_json_from_the_site(
            "/memberships",
            &sign_up("Choi Two", "choi@example.com", "Busan", false),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "EMAIL_TAKEN");
    assert_eq!(ids(&service).await, vec![choi]);
    assert_eq!(
        service.stored(choi).await.unwrap().name.as_deref(),
        Some("Choi")
    );
    assert!(resumed(&service, choi).await.is_empty());
}

#[tokio::test]
async fn of_two_sign_ups_that_go_on_with_the_same_pending_member_only_one_does() {
    let service = Membership::start().await;
    let park = leave_pending(&service, "Park", "park@example.com").await;
    let mut other = service.database.pool().begin().await.unwrap();
    sqlx::query(
        "UPDATE membership SET account_pending_since = account_pending_since + interval '1 second' \
         WHERE membership_id = $1",
    )
    .bind(park)
    .execute(&mut *other)
    .await
    .unwrap();

    let signing_up = {
        let client = service.client().clone();
        let url = format!("{}/memberships", service.service);
        tokio::spawn(async move {
            let reply = client
                .post(url)
                .header("content-type", "application/json")
                .header("x-jaypay-customer-site", "true")
                .body(sign_up("Park Two", "park@example.com", "Busan", false))
                .send()
                .await
                .unwrap();
            (reply.status(), reply.json::<Value>().await.unwrap())
        })
    };
    let waited = std::time::Instant::now();
    loop {
        assert!(
            waited.elapsed() < Duration::from_secs(10),
            "the sign-up never waited for the row of the pending member"
        );
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' AND query LIKE '%FOR UPDATE%'",
        )
        .fetch_one(service.database.pool())
        .await
        .unwrap();
        if waiting > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    other.commit().await.unwrap();

    let (status, answer) = signing_up.await.unwrap();
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "SIGN_UP_IN_PROGRESS");
    assert_eq!(
        service.stored(park).await.unwrap().name.as_deref(),
        Some("Park")
    );
    assert!(actions(&service, park).await.is_empty());
    assert_eq!(service.keycloak.calls_to(Method::POST, "/users").len(), 1);
}

#[tokio::test]
async fn the_check_of_these_tests_takes_a_member_whose_wait_began_after_the_clock_of_the_database()
{
    let service = Membership::start().await;
    let kim = leave_pending(&service, "Kim", "kim@example.com").await;
    sqlx::query(
        "UPDATE membership SET account_pending_since = now() + interval '2 seconds' \
         WHERE membership_id = $1",
    )
    .bind(kim)
    .execute(service.database.pool())
    .await
    .unwrap();

    check_what_is_pending(&service).await;

    assert_eq!(pending(&service).await[0]["checks"], 1);
}

#[tokio::test]
async fn the_pending_members_page_oldest_first_after_the_mark_of_the_page_before_with_their_total()
{
    let service = Membership::start().await;
    for id in 1..=4 {
        service.insert(id, Some("Kim"), "Seoul", true, false).await;
    }
    sqlx::query(
        "UPDATE membership SET account_state = 'PENDING', account_checks = 0, \
         account_pending_since = timestamptz '2026-12-01 00:00:00+00' + make_interval(secs => CASE membership_id WHEN 2 THEN 1 ELSE 0 END) \
         WHERE membership_id IN (1, 2, 3)",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
    let ids = |page: &Value| -> Vec<String> {
        page["pendingAccounts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pending| pending["membershipId"].as_str().unwrap().to_owned())
            .collect()
    };

    let (status, first) = service
        .get_as_staff("/memberships/pending-accounts?size=2")
        .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(ids(&first), ["1", "3"]);
    assert_eq!(first["total"], 3);
    let after = first["nextAfter"].as_str().unwrap().to_owned();
    let (status, second) = service
        .get_as_staff(&format!(
            "/memberships/pending-accounts?size=2&after={after}"
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(ids(&second), ["2"]);
    assert_eq!(second["nextAfter"], Value::Null);
    assert_eq!(second["total"], 3);
    assert_eq!(
        pending(&service)
            .await
            .iter()
            .map(|pending| pending["membershipId"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["1", "3", "2"]
    );
    for refused in ["size=0", "before=1", "after=1", "after=x.1"] {
        let (status, answer) = service
            .get_as_staff(&format!("/memberships/pending-accounts?{refused}"))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(answer["error"], "INVALID_QUEUE_PAGE", "{refused}");
    }
}

#[tokio::test]
async fn a_request_without_a_page_gets_the_first_fifty_pending_members_and_the_mark_of_the_next_page()
 {
    let service = Membership::start().await;
    for id in 1..=51 {
        service.insert(id, Some("Kim"), "Seoul", true, false).await;
    }
    sqlx::query(
        "UPDATE membership SET account_state = 'PENDING', account_checks = 0, \
         account_pending_since = timestamptz '2026-12-01 00:00:00+00'",
    )
    .execute(service.database.pool())
    .await
    .unwrap();

    let (status, first) = service.get_as_staff("/memberships/pending-accounts").await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let after = first["nextAfter"].as_str().unwrap();
    let (_, second) = service
        .get_as_staff(&format!("/memberships/pending-accounts?after={after}"))
        .await;

    assert_eq!(first["pendingAccounts"].as_array().unwrap().len(), 50);
    assert_eq!(first["pendingAccounts"][0]["membershipId"], "1");
    assert_eq!(first["total"], 51);
    assert_eq!(second["pendingAccounts"].as_array().unwrap().len(), 1);
    assert_eq!(second["pendingAccounts"][0]["membershipId"], "51");
    assert_eq!(second["nextAfter"], Value::Null);
}

#[tokio::test]
async fn signing_up_again_leaves_the_valid_flag_of_the_pending_member_as_it_is_stored() {
    let service = Membership::start().await;
    let new = leave_pending(&service, "Kim", "kim@example.com").await;
    let from_0_22_0 = leave_pending(&service, "Lee", "lee@example.com").await;
    sqlx::query("UPDATE membership SET is_valid = true WHERE membership_id = $1")
        .bind(from_0_22_0)
        .execute(service.database.pool())
        .await
        .unwrap();

    let mut answers = Vec::new();
    for (name, email) in [
        ("Kim Minji", "kim@example.com"),
        ("Lee Jun", "lee@example.com"),
    ] {
        let (status, answer) = service
            .post_json_from_the_site("/memberships", &sign_up(name, email, "Busan", false))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answers.push((answer["membershipId"].clone(), answer["valid"].clone()));
    }

    assert_eq!(
        answers,
        [
            (json!(new.to_string()), json!(false)),
            (json!(from_0_22_0.to_string()), json!(true)),
        ]
    );
    assert!(!service.stored(new).await.unwrap().is_valid);
    assert!(service.stored(from_0_22_0).await.unwrap().is_valid);
    for member in [new, from_0_22_0] {
        let fields: Vec<String> = resumed(&service, member)
            .await
            .into_iter()
            .map(|change| change.0)
            .collect();
        assert!(!fields.contains(&"VALID".to_owned()), "{fields:?}");
    }
}
