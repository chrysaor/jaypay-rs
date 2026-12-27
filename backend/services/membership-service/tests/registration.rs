mod support;

use std::time::Duration;

use axum::http::Method;
use membership_service::{adapter::vault::Aes, application::Encryption};
use reqwest::StatusCode;
use serde_json::json;
use support::{
    Keycloak, Membership, Reply, TEST_TIMEOUT, assert_default_error, assert_refused, id, listener,
    password, sign_up, url,
};

const NOT_AVAILABLE: &str =
    "The sign-in service could not be reached, so nothing changed. Send the same request again.";
const NOT_CONFIRMED: &str = "The sign-in service did not answer in time, so it is not known whether it took the request. Send the same request again.";
const REFUSE_THE_SERVICE: &str = "The sign-in service refused membership-service, so nothing changed. An operator has to fix the client of membership-service in Keycloak first.";

#[tokio::test]
async fn a_member_keeps_no_refresh_token() {
    let service = Membership::start().await;

    let columns = service.columns().await;

    assert!(columns.contains(&"membership_id".to_owned()), "{columns:?}");
    assert!(
        !columns.contains(&"refresh_token".to_owned()),
        "{columns:?}"
    );
}

#[tokio::test]
async fn a_sign_up_stores_the_member_with_the_email_sealed_by_the_vault_key_before_it_opens_the_account()
 {
    let service = Membership::start().await;

    let answer = service
        .sign_up("Kim Jay", "kim@example.com", "Seoul", true)
        .await;

    assert_eq!(
        answer,
        json!({
            "membershipId": answer["membershipId"],
            "name": "Kim Jay",
            "email": "kim@example.com",
            "address": "Seoul",
            "valid": false,
            "corp": true,
        })
    );
    let stored = service.stored(id(&answer)).await.unwrap();
    let sealed = stored.email.unwrap();
    assert_ne!(sealed, "kim@example.com");
    assert_eq!(
        Aes::new(&service.vault.key)
            .unwrap()
            .open(&sealed)
            .as_deref(),
        Some("kim@example.com")
    );
    assert_eq!(stored.name.as_deref(), Some("Kim Jay"));
    assert_eq!(stored.address.as_deref(), Some("Seoul"));
    assert!(!stored.is_valid);
    assert!(stored.is_corp);

    let token = service.keycloak.calls_to(
        Method::POST,
        "/realms/customer/protocol/openid-connect/token",
    );
    assert_eq!(token.len(), 1);
    assert_eq!(
        token[0].header("content-type"),
        "application/x-www-form-urlencoded"
    );
    let created = service
        .keycloak
        .calls_to(Method::POST, "/admin/realms/customer/users");
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].members_stored, Some(1));
    assert_eq!(
        created[0].header("authorization"),
        format!("Bearer {}", service.keycloak.access)
    );
    let user = created[0].json();
    let password = user["credentials"][0]["value"].clone();
    assert!(password.is_string());
    assert_eq!(
        user,
        json!({
            "username": "kim@example.com",
            "email": "kim@example.com",
            "firstName": "Kim Jay",
            "emailVerified": false,
            "enabled": true,
            "attributes": { "membership_id": [answer["membershipId"]] },
            "credentials": [{ "type": "password", "value": password, "temporary": false }],
        })
    );
}

#[tokio::test]
async fn members_get_ids_in_a_row_from_the_sequence() {
    let service = Membership::start().await;

    let mut ids = Vec::new();
    for number in 0..3 {
        let answer = service
            .sign_up("Kim", &format!("kim{number}@example.com"), "Seoul", false)
            .await;
        ids.push(id(&answer));
    }

    assert_eq!(ids, [1, 2, 3]);
}

#[tokio::test]
async fn a_sign_up_is_checked_field_by_field_in_one_order_and_stores_nothing_it_refuses() {
    let service = Membership::start().await;
    let long = "x".repeat(256);
    let blank = " ";
    let fits = "\u{e9}".repeat(255);
    let cases = [
        (json!({}), "NAME_REQUIRED", "Send a name that is not blank."),
        (
            json!({ "name": " \t\u{2003}" }),
            "NAME_REQUIRED",
            "Send a name that is not blank.",
        ),
        (
            json!({ "name": long }),
            "NAME_TOO_LONG",
            "Send a name of at most 255 characters.",
        ),
        (
            json!({ "name": "\u{1F600}".repeat(128) }),
            "NAME_TOO_LONG",
            "Send a name of at most 255 characters.",
        ),
        (
            json!({ "name": fits }),
            "EMAIL_REQUIRED",
            "Send an email address that is not blank.",
        ),
        (
            json!({ "name": "Kim", "email": "kim @example.com" }),
            "EMAIL_MALFORMED",
            "Send an email address of the form name@example.com.",
        ),
        (
            json!({ "name": "Kim", "email": "kim@example" }),
            "EMAIL_MALFORMED",
            "Send an email address of the form name@example.com.",
        ),
        (
            json!({ "name": "Kim", "email": "kim@example.com", "password": blank }),
            "PASSWORD_REQUIRED",
            "Send a password.",
        ),
        (
            json!({ "name": "Kim", "email": "kim@example.com", "password": password(), "address": "" }),
            "ADDRESS_REQUIRED",
            "Send an address that is not blank.",
        ),
        (
            json!({ "name": "Kim", "email": "kim@example.com", "password": password(), "address": long }),
            "ADDRESS_TOO_LONG",
            "Send an address of at most 255 characters.",
        ),
    ];

    for (body, error, message) in cases {
        let (status, answer) = service.post_json("/memberships", &body.to_string()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_refused(&answer, error, message);
    }
    assert_eq!(service.count().await, 0);
    assert!(service.keycloak.calls().is_empty());
}

#[tokio::test]
async fn a_body_that_is_not_json_or_not_an_object_gets_the_default_error() {
    let service = Membership::start().await;

    for body in [
        "",
        "not json",
        "[]",
        "\"Kim\"",
        "null",
        r#"{"name":{"first":"Kim"}}"#,
        r#"{"corp":"maybe"}"#,
    ] {
        let (status, answer) = service.post_json("/memberships", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_default_error(&answer, 400, "Bad Request", "/memberships");
    }
    let (status, answer) = service
        .send(
            service
                .client()
                .post(format!("{}/memberships", service.service))
                .header("content-type", "text/plain")
                .body(sign_up("Kim", "kim@example.com", "Seoul", false)),
        )
        .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_default_error(&answer, 415, "Unsupported Media Type", "/memberships");
    assert_eq!(service.count().await, 0);
}

#[tokio::test]
async fn a_field_is_read_only_in_its_own_json_type_and_an_unknown_field_is_ignored() {
    let service = Membership::start().await;
    let password = support::generated(12);
    let with = |field: &str| {
        format!(
            r#"{{"email":"kim@example.com","password":"{password}","address":"Seoul",{field}}}"#
        )
    };

    for refused in [
        r#""name":12.50"#,
        r#""name":true"#,
        r#""name":["Kim"]"#,
        r#""name":"Kim","corp":1"#,
        r#""name":"Kim","corp":"true""#,
        r#""name":"Kim","corp":"True""#,
    ] {
        let (status, answer) = service.post_json("/memberships", &with(refused)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}: {answer}");
        assert_eq!(answer["error"], "Bad Request", "{refused}");
    }

    let (status, answer) = service
        .post_json(
            "/memberships",
            &with(r#""name":"Kim","corp":null,"isCorp":true,"unknown":[1]"#),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["name"], "Kim");
    assert_eq!(answer["corp"], false);
}

#[tokio::test]
async fn an_account_keycloak_refuses_leaves_no_member_behind() {
    let cases = [
        (
            Reply::with(409, ""),
            409,
            "EMAIL_TAKEN",
            "An account with this email address exists. Sign in with it.",
        ),
        (
            Reply::with(
                400,
                r#"{"error":"invalidPasswordMinLengthMessage","error_description":"Invalid password: minimum length 8."}"#,
            ),
            400,
            "PASSWORD_REFUSED",
            "Invalid password: minimum length 8.",
        ),
        (
            Reply::with(400, r#"{"errorMessage":"invalid email"}"#),
            400,
            "ACCOUNT_REFUSED",
            "The account was refused. Check the email address.",
        ),
        (
            Reply::with(400, "not json"),
            400,
            "ACCOUNT_REFUSED",
            "The account was refused. Check the email address.",
        ),
        (
            Reply::with(500, ""),
            503,
            "ACCOUNTS_NOT_AVAILABLE",
            NOT_AVAILABLE,
        ),
        (
            Reply::with(401, ""),
            500,
            "ACCOUNTS_REFUSE_THE_SERVICE",
            REFUSE_THE_SERVICE,
        ),
        (
            Reply::with(403, ""),
            500,
            "ACCOUNTS_REFUSE_THE_SERVICE",
            REFUSE_THE_SERVICE,
        ),
    ];
    let service = Membership::start().await;

    for (reply, status, error, message) in cases {
        service.keycloak.answer(|script| script.create = reply);
        let (answered, answer) = service
            .post_json(
                "/memberships",
                &sign_up("Kim", "kim@example.com", "Seoul", false),
            )
            .await;
        assert_eq!(answered.as_u16(), status, "{error}");
        assert_refused(&answer, error, message);
        assert_eq!(service.count().await, 0, "{error}");
    }
}

#[tokio::test]
async fn a_service_token_keycloak_does_not_give_stops_the_sign_up_before_the_account() {
    let cases = [
        (
            Reply::with(400, ""),
            500,
            "ACCOUNTS_REFUSE_THE_SERVICE",
            REFUSE_THE_SERVICE,
        ),
        (
            Reply::with(401, ""),
            500,
            "ACCOUNTS_REFUSE_THE_SERVICE",
            REFUSE_THE_SERVICE,
        ),
        (
            Reply::with(502, ""),
            503,
            "ACCOUNTS_NOT_AVAILABLE",
            NOT_AVAILABLE,
        ),
        (
            Reply::with(200, "{}"),
            503,
            "ACCOUNTS_NOT_AVAILABLE",
            NOT_AVAILABLE,
        ),
    ];
    let service = Membership::start().await;

    for (reply, status, error, message) in cases {
        service.keycloak.answer(|script| script.token = reply);
        let (answered, answer) = service
            .post_json(
                "/memberships",
                &sign_up("Kim", "kim@example.com", "Seoul", false),
            )
            .await;
        assert_eq!(answered.as_u16(), status, "{error}");
        assert_refused(&answer, error, message);
        assert_eq!(service.count().await, 0);
    }
    assert!(service.keycloak.calls_to(Method::POST, "/users").is_empty());
}

#[tokio::test]
async fn a_keycloak_that_cannot_be_reached_leaves_no_member_behind() {
    let closed = url(listener().await.local_addr().unwrap());
    let service =
        Membership::start_with(support::Postgres::start().await, Keycloak::new(), closed).await;

    let (status, answer) = service
        .post_json(
            "/memberships",
            &sign_up("Kim", "kim@example.com", "Seoul", false),
        )
        .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_refused(&answer, "ACCOUNTS_NOT_AVAILABLE", NOT_AVAILABLE);
    assert_eq!(service.count().await, 0);
}

#[tokio::test]
async fn an_account_keycloak_did_not_confirm_in_time_is_looked_up_by_the_membership_id() {
    let late = TEST_TIMEOUT + Duration::from_millis(500);
    let service = Membership::start().await;

    service.keycloak.answer(|script| {
        script.create = Reply::with(201, "").late(late);
        script.lookup = Reply::with(200, Keycloak::has_account("1", "kim@example.com"));
    });
    let found = service
        .sign_up("Kim", "kim@example.com", "Seoul", false)
        .await;
    assert_eq!(id(&found), 1);
    assert!(service.stored(1).await.is_some());
    let lookups = service
        .keycloak
        .calls_to(Method::GET, "/admin/realms/customer/users");
    assert_eq!(
        lookups[0].query.as_deref(),
        Some("briefRepresentation=false&q=membership_id%3A1")
    );

    service.keycloak.answer(|script| {
        script.lookup = Reply::with(200, Keycloak::has_account("21", "lee@example.com"))
    });
    let (status, answer) = service
        .post_json(
            "/memberships",
            &sign_up("Lee", "lee@example.com", "Busan", false),
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_refused(&answer, "ACCOUNTS_NOT_AVAILABLE", NOT_AVAILABLE);
    assert!(service.stored(2).await.is_none());

    service
        .keycloak
        .answer(|script| script.lookup = Reply::with(500, ""));
    let (status, answer) = service
        .post_json(
            "/memberships",
            &sign_up("Park", "park@example.com", "Incheon", false),
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_refused(&answer, "ACCOUNT_NOT_CONFIRMED", NOT_CONFIRMED);
    assert!(service.stored(3).await.is_some());
}

#[tokio::test]
async fn the_customer_site_signs_up_a_member_and_never_a_corporate_one() {
    let service = Membership::start().await;

    let (status, body) = service
        .post_json_from_the_site(
            "/memberships",
            &sign_up("Jay Shop", "shop@example.com", "Seoul", true),
        )
        .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_refused(
        &body,
        "CORPORATE_BY_STAFF",
        "Sign up without the corporate flag. The staff makes a member corporate.",
    );
    assert_eq!(service.count().await, 0);

    let (status, body) = service
        .post_json_from_the_site(
            "/memberships",
            &sign_up("Jay Shop", "shop@example.com", "Seoul", false),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["corp"], false);
}
