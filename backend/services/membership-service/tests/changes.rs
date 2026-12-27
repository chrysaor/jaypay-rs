mod support;

use axum::http::Method;
use membership_service::{adapter::vault::Aes, application::Encryption};
use reqwest::StatusCode;
use serde_json::json;
use support::{Keycloak, Membership, Reply, assert_refused, edit, id};

#[tokio::test]
async fn a_change_renames_the_account_first_then_the_member_of_the_path() {
    let service = Membership::start().await;
    let first = id(&service
        .sign_up("Kim", "kim@example.com", "Seoul", true)
        .await);
    let second = id(&service
        .sign_up("Lee", "lee@example.com", "Busan", false)
        .await);
    service.keycloak.answer(|script| {
        script.lookup = Reply::with(
            200,
            Keycloak::has_account(&first.to_string(), "kim@example.com"),
        )
    });

    let (status, answer) = service
        .put_as_staff(
            &format!("/memberships/{first}"),
            &edit(&first.to_string(), "Kim Jay", "jay@example.com", "Jeju"),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer,
        json!({
            "membershipId": first.to_string(),
            "name": "Kim Jay",
            "email": "jay@example.com",
            "address": "Jeju",
            "valid": true,
            "corp": false,
        })
    );
    let changed = service.stored(first).await.unwrap();
    assert_eq!(changed.name.as_deref(), Some("Kim Jay"));
    assert_eq!(changed.address.as_deref(), Some("Jeju"));
    assert!(!changed.is_corp);
    assert_eq!(
        Aes::new(&service.vault.key)
            .unwrap()
            .open(&changed.email.unwrap())
            .as_deref(),
        Some("jay@example.com")
    );
    assert_eq!(
        service.stored(second).await.unwrap().name.as_deref(),
        Some("Lee")
    );

    let lookup = service
        .keycloak
        .calls_to(Method::GET, "/admin/realms/customer/users");
    assert_eq!(
        lookup[0].query.as_deref(),
        Some(format!("briefRepresentation=false&q=membership_id%3A{first}").as_str())
    );
    let put = service.keycloak.calls_to(
        Method::PUT,
        &format!("/admin/realms/customer/users/user-{first}"),
    );
    assert_eq!(put.len(), 1);
    assert_eq!(
        put[0].header("authorization"),
        format!("Bearer {}", service.keycloak.access)
    );
    assert_eq!(
        put[0].json(),
        json!({
            "id": format!("user-{first}"),
            "username": "jay@example.com",
            "email": "jay@example.com",
            "firstName": "Kim Jay",
            "enabled": true,
            "attributes": { "membership_id": [first.to_string()], "locale": ["ko"] },
        })
    );
}

#[tokio::test]
async fn a_member_without_an_account_is_changed_without_one() {
    let service = Membership::start().await;
    let member = id(&service
        .sign_up("Kim", "kim@example.com", "Seoul", true)
        .await);

    let (status, _) = service
        .put_as_staff(
            &format!("/memberships/{member}"),
            &edit(&member.to_string(), "Kim", "kim@example.com", "Jeju"),
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        service.stored(member).await.unwrap().address.as_deref(),
        Some("Jeju")
    );
    assert!(service.keycloak.calls_to(Method::PUT, "/users").is_empty());
}

#[tokio::test]
async fn a_change_keycloak_refuses_changes_nothing() {
    let service = Membership::start().await;
    let member = id(&service
        .sign_up("Kim", "kim@example.com", "Seoul", true)
        .await);
    let named = member.to_string();
    service.keycloak.answer(|script| {
        script.lookup = Reply::with(200, Keycloak::has_account(&named, "kim@example.com"));
        script.change = Reply::with(409, "");
    });

    let (status, answer) = service
        .put_as_staff(
            &format!("/memberships/{member}"),
            &edit(&named, "Kim", "lee@example.com", "Jeju"),
        )
        .await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_refused(
        &answer,
        "EMAIL_TAKEN",
        "Another account has this email address, so nothing changed.",
    );
    assert_eq!(
        service.stored(member).await.unwrap().address.as_deref(),
        Some("Seoul")
    );

    service
        .keycloak
        .answer(|script| script.lookup = Reply::with(200, "not json"));
    let (status, answer) = service
        .put_as_staff(
            &format!("/memberships/{member}"),
            &edit(&named, "Kim", "lee@example.com", "Jeju"),
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer["error"], "ACCOUNTS_NOT_AVAILABLE");
}

#[tokio::test]
async fn a_change_is_checked_like_a_sign_up_without_the_password() {
    let service = Membership::start().await;
    let cases = [
        (
            json!({ "membershipId": "2", "name": "Kim" }),
            "MEMBERSHIP_ID_MISMATCH",
            "The body names another membership than the path. Send the id of the path, or none.",
        ),
        (
            json!({ "membershipId": "x1", "name": "Kim" }),
            "MEMBERSHIP_ID_MISMATCH",
            "The body names another membership than the path. Send the id of the path, or none.",
        ),
        (
            json!({ "name": "Kim" }),
            "EMAIL_REQUIRED",
            "Send an email address that is not blank.",
        ),
        (
            json!({ "name": "Kim", "email": "kim@example.com", "address": "\u{a0}" }),
            "ADDRESS_REQUIRED",
            "Send an address that is not blank.",
        ),
        (
            json!({ "membershipId": "1", "name": "", "email": "kim" }),
            "NAME_REQUIRED",
            "Send a name that is not blank.",
        ),
        (
            json!({ "membershipId": "1", "name": "Kim", "email": "kim" }),
            "EMAIL_MALFORMED",
            "Send an email address of the form name@example.com.",
        ),
        (
            json!({ "membershipId": "1", "name": "Kim", "email": "kim@example.com" }),
            "ADDRESS_REQUIRED",
            "Send an address that is not blank.",
        ),
    ];

    for (body, error, message) in cases {
        let (status, answer) = service.put_json("/memberships/1", &body.to_string()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_refused(&answer, error, message);
    }
    assert!(service.keycloak.calls().is_empty());
}

#[tokio::test]
async fn a_change_of_a_member_that_is_not_stored_answers_404_before_keycloak() {
    let service = Membership::start().await;

    for named in ["404", "x7"] {
        let path = format!("/memberships/{named}");
        let (status, answer) = service
            .put_as_staff(&path, &edit(named, "Kim", "kim@example.com", "Seoul"))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{named}");
        assert_refused(
            &answer,
            "MEMBERSHIP_NOT_FOUND",
            &format!("No membership has the id {named}."),
        );
    }
    assert!(service.keycloak.calls().is_empty());
    assert_eq!(service.count().await, 0);
}

#[tokio::test]
async fn a_change_that_names_another_member_in_the_body_changes_neither() {
    let service = Membership::start().await;
    let first = id(&service
        .sign_up("Kim", "kim@example.com", "Seoul", true)
        .await);
    let second = id(&service
        .sign_up("Lee", "lee@example.com", "Busan", false)
        .await);
    let asked = service.keycloak.calls().len();

    let (status, answer) = service
        .put_as_staff(
            &format!("/memberships/{second}"),
            &edit(&first.to_string(), "Kim Jay", "jay@example.com", "Jeju"),
        )
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_refused(
        &answer,
        "MEMBERSHIP_ID_MISMATCH",
        "The body names another membership than the path. Send the id of the path, or none.",
    );
    assert_eq!(service.keycloak.calls().len(), asked);
    for (member, name) in [(first, "Kim"), (second, "Lee")] {
        assert_eq!(
            service.stored(member).await.unwrap().name.as_deref(),
            Some(name)
        );
    }
}

#[tokio::test]
async fn a_change_without_an_id_in_the_body_changes_the_member_of_the_path() {
    let service = Membership::start().await;
    let member = id(&service
        .sign_up("Kim", "kim@example.com", "Seoul", true)
        .await);
    let body = json!({
        "name": "Kim", "email": "kim@example.com", "address": "Jeju",
        "reasonCode": "CUSTOMER_REQUEST", "reason": "The member asked for it",
    });

    let (status, answer) = service
        .put_as_staff(&format!("/memberships/{member}"), &body.to_string())
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["membershipId"], json!(member.to_string()));
    assert_eq!(
        service.stored(member).await.unwrap().address.as_deref(),
        Some("Jeju")
    );
}

#[tokio::test]
async fn a_change_at_the_route_without_an_id_needs_a_number_in_the_body() {
    let service = Membership::start().await;

    for body in [
        json!({ "name": "Kim" }),
        json!({ "membershipId": "x7", "name": "Kim" }),
    ] {
        let (status, answer) = service
            .put_as_staff("/memberships/merchants", &body.to_string())
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_refused(
            &answer,
            "MEMBERSHIP_ID_REQUIRED",
            "Send the id of the membership to change.",
        );
    }
    assert!(service.keycloak.calls().is_empty());
}

#[tokio::test]
async fn a_change_ignores_the_valid_flag_that_a_console_of_0_22_0_sends() {
    let service = Membership::start().await;
    let valid = id(&service
        .sign_up("Kim", "kim@example.com", "Seoul", false)
        .await);
    let not_valid = id(&service
        .sign_up("Lee", "lee@example.com", "Busan", false)
        .await);
    sqlx::query("UPDATE membership SET is_valid = false WHERE membership_id = $1")
        .bind(not_valid)
        .execute(service.database.pool())
        .await
        .unwrap();

    for (member, email, sent, stays) in [
        (valid, "kim@example.com", json!(false), true),
        (valid, "kim@example.com", json!(true), true),
        (valid, "kim@example.com", json!("no"), true),
        (not_valid, "lee@example.com", json!(true), false),
        (not_valid, "lee@example.com", json!(false), false),
    ] {
        let body = json!({
            "name": "Renamed", "email": email, "address": "Jeju", "valid": sent,
            "reasonCode": "CUSTOMER_REQUEST", "reason": "The member asked for it",
        });

        let (status, answer) = service
            .put_as_staff(&format!("/memberships/{member}"), &body.to_string())
            .await;

        assert_eq!(status, StatusCode::OK, "{body}: {answer}");
        assert_eq!(answer["valid"], stays, "{body}");
        assert_eq!(
            service.stored(member).await.unwrap().is_valid,
            stays,
            "{body}"
        );
    }
    let changes_of_valid: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM membership_change WHERE field = 'VALID' AND value_before IS NOT NULL",
    )
    .fetch_one(service.database.pool())
    .await
    .unwrap();
    assert_eq!(changes_of_valid, 0);
}
