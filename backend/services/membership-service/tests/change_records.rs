mod support;

use membership_service::{adapter::vault::Aes, application::Encryption};
use reqwest::{RequestBuilder, StatusCode};
use serde_json::{Value, json};
use support::{CALLER, Membership, Reply, id, password};

const STAFF: &str = "operator-kim";
const SITE: &str = "x-jaypay-customer-site";
const MEMBER: &str = "x-jaypay-member-id";
const SIGNED_UP: &str = "Signed up by a request from inside the network, which names no person";
const SIGN_UP_UNDONE: &str =
    "The sign-in service did not create the account, so the sign-up was undone";

type Row = (
    String,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

async fn rows(service: &Membership, member: i64) -> Vec<Row> {
    sqlx::query_as(
        "SELECT field, value_before, value_after, changed_by, staff, reason_code, reason, service, \
         service_proof FROM membership_change WHERE membership_id = $1 ORDER BY change_id",
    )
    .bind(member)
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

fn opened(service: &Membership, mut rows: Vec<Row>) -> Vec<Row> {
    let aes = Aes::new(&service.vault.key).unwrap();
    for row in &mut rows {
        if row.0 == "EMAIL" {
            for value in [&mut row.1, &mut row.2] {
                if let Some(sealed) = value.as_ref() {
                    assert!(!sealed.contains('@'), "{sealed}");
                    *value = aes.open(sealed);
                }
            }
        }
    }
    rows
}

fn row(
    field: &str,
    before: Option<&str>,
    after: Option<&str>,
    changed_by: &str,
    staff: Option<&str>,
    code: Option<&str>,
    reason: Option<&str>,
) -> Row {
    (
        field.to_owned(),
        before.map(str::to_owned),
        after.map(str::to_owned),
        changed_by.to_owned(),
        staff.map(str::to_owned),
        code.map(str::to_owned),
        reason.map(str::to_owned),
        (changed_by == "SYSTEM").then(|| CALLER.to_owned()),
        (changed_by == "SYSTEM").then(|| "DECLARED".to_owned()),
    )
}

fn signed_up(name: &str, email: &str, address: &str, corp: bool, by: &str) -> Vec<Row> {
    let (code, reason) = if by == "SYSTEM" {
        (Some("INSIDE_THE_NETWORK"), Some(SIGNED_UP))
    } else {
        (None, None)
    };
    let corp = corp.to_string();
    [
        ("NAME", name),
        ("EMAIL", email),
        ("ADDRESS", address),
        ("VALID", "true"),
        ("CORP", corp.as_str()),
    ]
    .into_iter()
    .map(|(field, value)| row(field, None, Some(value), by, None, code, reason))
    .collect()
}

fn edit(member: i64, name: &str, address: &str, corp: bool, extra: Value) -> Value {
    let mut body = json!({
        "membershipId": member.to_string(),
        "name": name,
        "email": "kim@example.com",
        "address": address,
        "corp": corp,
    });
    body.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    body
}

fn put(service: &Membership, member: i64, body: &Value) -> RequestBuilder {
    service
        .client()
        .put(format!("{}/memberships/{member}", service.service))
        .json(body)
}

async fn kim(service: &Membership) -> i64 {
    id(&service
        .sign_up("Kim", "kim@example.com", "Seoul", false)
        .await)
}

fn reason() -> Value {
    json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "The member called", "reference": "CALL-7"})
}

#[tokio::test]
async fn a_change_by_staff_writes_a_row_for_each_field_it_changed_with_the_staff_member_and_the_reason()
 {
    let service = Membership::start().await;
    let member = kim(&service).await;

    let (status, answer) = service
        .send(
            put(
                &service,
                member,
                &edit(member, "Kim Jay", "Jeju", true, reason()),
            )
            .header("x-jaypay-staff", STAFF),
        )
        .await;
    let (unchanged, _) = service
        .send(
            put(
                &service,
                member,
                &edit(member, "Kim Jay", "Jeju", true, reason()),
            )
            .header("x-jaypay-staff", STAFF),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(unchanged, StatusCode::OK);
    let staff = |field, before, after| {
        row(
            field,
            Some(before),
            Some(after),
            "STAFF",
            Some(STAFF),
            Some("CUSTOMER_REQUEST"),
            Some("The member called"),
        )
    };
    let mut expected = signed_up("Kim", "kim@example.com", "Seoul", false, "SYSTEM");
    expected.extend([
        staff("NAME", "Kim", "Kim Jay"),
        staff("ADDRESS", "Seoul", "Jeju"),
        staff("CORP", "false", "true"),
    ]);
    assert_eq!(opened(&service, rows(&service, member).await), expected);
    let reference: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT reference FROM membership_change WHERE membership_id = $1 AND changed_by = 'STAFF'",
    )
    .bind(member)
    .fetch_all(service.database.pool())
    .await
    .unwrap();
    assert_eq!(reference, vec![Some("CALL-7".to_owned()); 3]);
}

#[tokio::test]
async fn a_change_keeps_a_member_that_is_not_valid_as_it_is_and_records_no_change_of_valid() {
    let service = Membership::start().await;
    let member = kim(&service).await;
    sqlx::query("UPDATE membership SET is_valid = false WHERE membership_id = $1")
        .bind(member)
        .execute(service.database.pool())
        .await
        .unwrap();

    let (status, answer) = service
        .send(
            put(
                &service,
                member,
                &edit(member, "Kim Jay", "Seoul", false, reason()),
            )
            .header("x-jaypay-staff", STAFF),
        )
        .await;
    let (by_member, mine) = service
        .send(
            put(
                &service,
                member,
                &edit(member, "Kim J", "Seoul", false, json!({})),
            )
            .header(SITE, "true")
            .header(MEMBER, member.to_string()),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["valid"], false);
    assert_eq!(by_member, StatusCode::OK, "{mine}");
    assert_eq!(mine["valid"], false);
    assert!(!service.stored(member).await.unwrap().is_valid);
    let fields: Vec<String> = rows(&service, member)
        .await
        .into_iter()
        .filter(|row| row.3 != "SYSTEM")
        .map(|row| row.0)
        .collect();
    assert_eq!(fields, ["NAME", "NAME"]);
}

#[tokio::test]
async fn a_sign_up_writes_its_first_values_as_the_member_or_the_system_and_never_the_password() {
    let service = Membership::start().await;
    let by_the_system = kim(&service).await;
    let secret = password();
    let (status, answer) = service
        .post_json_from_the_site(
            "/memberships",
            &json!({"name": "Lee", "email": "lee@example.com", "password": secret, "address": "Busan"})
                .to_string(),
        )
        .await;
    let by_the_member = id(&answer);

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        opened(&service, rows(&service, by_the_system).await),
        signed_up("Kim", "kim@example.com", "Seoul", false, "SYSTEM")
    );
    assert_eq!(
        opened(&service, rows(&service, by_the_member).await),
        signed_up("Lee", "lee@example.com", "Busan", false, "MEMBER")
    );
    let everything: Vec<String> =
        sqlx::query_scalar("SELECT row_to_json(membership_change)::text FROM membership_change")
            .fetch_all(service.database.pool())
            .await
            .unwrap();
    assert!(
        everything.iter().all(|row| !row.contains(&secret)),
        "{everything:?}"
    );
}

#[tokio::test]
async fn a_sign_up_from_inside_the_network_that_names_no_service_is_refused_and_stores_nothing() {
    let service = Membership::start().await;
    let unnamed = reqwest::Client::new();

    let mut answers = Vec::new();
    for caller in [None, Some("  ")] {
        let mut request = unnamed
            .post(format!("{}/memberships", service.service))
            .header("content-type", "application/json")
            .body(support::sign_up("Kim", "kim@example.com", "Seoul", false));
        if let Some(caller) = caller {
            request = request.header("x-jaypay-service", caller);
        }
        let (status, body) = service.send(request).await;
        answers.push((status.as_u16(), body["error"].clone()));
    }

    assert_eq!(answers, vec![(403, json!("SERVICE_NOT_NAMED")); 2]);
    assert_eq!(service.count().await, 0);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM membership_change")
        .fetch_one(service.database.pool())
        .await
        .unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn a_sign_up_the_sign_in_service_refuses_leaves_rows_that_say_it_was_undone() {
    let service = Membership::start().await;
    service
        .keycloak
        .answer(|script| script.create = Reply::with(409, ""));

    let (status, _) = service
        .post_json(
            "/memberships",
            &support::sign_up("Kim", "kim@example.com", "Seoul", true),
        )
        .await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(service.count().await, 0);
    let member: i64 = sqlx::query_scalar("SELECT max(membership_id) FROM membership_change")
        .fetch_one(service.database.pool())
        .await
        .unwrap();
    let mut expected = signed_up("Kim", "kim@example.com", "Seoul", true, "SYSTEM");
    expected.extend(
        signed_up("Kim", "kim@example.com", "Seoul", true, "SYSTEM")
            .into_iter()
            .map(|(field, _, value, ..)| {
                (
                    field,
                    value,
                    None,
                    "SYSTEM".to_owned(),
                    None,
                    Some("SIGN_UP_UNDONE".to_owned()),
                    Some(SIGN_UP_UNDONE.to_owned()),
                    Some("membership-service".to_owned()),
                    Some("SELF".to_owned()),
                )
            }),
    );
    assert_eq!(opened(&service, rows(&service, member).await), expected);
}

#[tokio::test]
async fn a_change_without_a_reason_a_known_reason_code_or_a_named_staff_member_is_refused_and_changes_nothing()
 {
    let service = Membership::start().await;
    let member = kim(&service).await;
    let changed = |extra: Value| edit(member, "Kim Jay", "Jeju", true, extra);

    let mut answers = Vec::new();
    for (staff, body) in [
        (Some(STAFF), changed(json!({"reasonCode": "OTHER"}))),
        (
            Some(STAFF),
            changed(json!({"reasonCode": "OTHER", "reason": "  "})),
        ),
        (Some(STAFF), changed(json!({"reason": "Looked at it"}))),
        (
            Some(STAFF),
            changed(json!({"reasonCode": "BECAUSE", "reason": "Looked at it"})),
        ),
        (
            None,
            changed(json!({"reasonCode": "OTHER", "reason": "Looked at it"})),
        ),
        (
            Some("  "),
            changed(json!({"reasonCode": "OTHER", "reason": "Looked at it"})),
        ),
    ] {
        let mut request = put(&service, member, &body);
        if let Some(staff) = staff {
            request = request.header("x-jaypay-staff", staff);
        }
        let (status, body) = service.send(request).await;
        answers.push((status.as_u16(), body["error"].as_str().unwrap().to_owned()));
    }

    assert_eq!(
        answers,
        [
            (400, "REVIEW_REASON_REQUIRED".to_owned()),
            (400, "REVIEW_REASON_REQUIRED".to_owned()),
            (400, "REVIEW_REASON_CODE_UNKNOWN".to_owned()),
            (400, "REVIEW_REASON_CODE_UNKNOWN".to_owned()),
            (403, "STAFF_NOT_NAMED".to_owned()),
            (403, "STAFF_NOT_NAMED".to_owned()),
        ]
    );
    let stored = service.stored(member).await.unwrap();
    assert_eq!(stored.name.as_deref(), Some("Kim"));
    assert!(!stored.is_corp);
    assert_eq!(rows(&service, member).await.len(), 5);
    assert!(
        service
            .keycloak
            .calls_to(axum::http::Method::GET, "/users")
            .is_empty()
    );
}

#[tokio::test]
async fn a_member_changes_its_own_profile_without_a_reason_but_neither_another_member_nor_its_corporate_flag()
 {
    let service = Membership::start().await;
    let member = kim(&service).await;
    let as_member = |request: RequestBuilder, who: i64| {
        request.header(SITE, "true").header(MEMBER, who.to_string())
    };

    let (own, answer) = service
        .send(as_member(
            put(
                &service,
                member,
                &edit(member, "Kim", "Jeju", false, json!({})),
            ),
            member,
        ))
        .await;
    let (other, other_answer) = service
        .send(as_member(
            put(
                &service,
                member,
                &edit(member, "Kim", "Busan", false, json!({})),
            ),
            member + 1,
        ))
        .await;
    let (corporate, corporate_answer) = service
        .send(as_member(
            put(
                &service,
                member,
                &edit(member, "Kim", "Jeju", true, json!({})),
            ),
            member,
        ))
        .await;

    assert_eq!(own, StatusCode::OK, "{answer}");
    assert_eq!(other, StatusCode::FORBIDDEN);
    assert_eq!(other_answer["error"], "NOT_YOUR_MEMBERSHIP");
    assert_eq!(corporate, StatusCode::FORBIDDEN);
    assert_eq!(corporate_answer["error"], "CORPORATE_BY_STAFF");
    let mut expected = signed_up("Kim", "kim@example.com", "Seoul", false, "SYSTEM");
    expected.push(row(
        "ADDRESS",
        Some("Seoul"),
        Some("Jeju"),
        "MEMBER",
        None,
        None,
        None,
    ));
    assert_eq!(opened(&service, rows(&service, member).await), expected);
    let stored = service.stored(member).await.unwrap();
    assert_eq!(stored.address.as_deref(), Some("Jeju"));
    assert!(!stored.is_corp);
}

#[tokio::test]
async fn a_change_whose_row_cannot_be_written_changes_nothing() {
    let service = Membership::start().await;
    let member = kim(&service).await;
    sqlx::query(
        "ALTER TABLE membership_change ADD CONSTRAINT refuses_every_row CHECK (field = 'NEVER') NOT VALID",
    )
    .execute(service.database.pool())
    .await
    .unwrap();

    let (status, _) = service
        .send(
            put(
                &service,
                member,
                &edit(member, "Kim Jay", "Jeju", true, reason()),
            )
            .header("x-jaypay-staff", STAFF),
        )
        .await;
    let (signed_up, _) = service
        .post_json(
            "/memberships",
            &support::sign_up("Lee", "lee@example.com", "Busan", false),
        )
        .await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let stored = service.stored(member).await.unwrap();
    assert_eq!(stored.name.as_deref(), Some("Kim"));
    assert_eq!(stored.address.as_deref(), Some("Seoul"));
    assert!(!stored.is_corp);
    assert_eq!(signed_up, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(service.count().await, 1);
}

#[tokio::test]
async fn a_row_of_the_history_is_neither_changed_nor_deleted() {
    let service = Membership::start().await;
    let member = kim(&service).await;
    let pool = service.database.pool();

    let changed = sqlx::query("UPDATE membership_change SET staff = 'somebody-else'")
        .execute(pool)
        .await;
    let deleted = sqlx::query("DELETE FROM membership_change")
        .execute(pool)
        .await;

    assert!(changed.is_err());
    assert!(deleted.is_err());
    assert_eq!(rows(&service, member).await.len(), 5);
}

#[tokio::test]
async fn staff_and_the_member_read_its_history_newest_first_and_only_staff_reads_who_changed_it() {
    let service = Membership::start().await;
    let member = kim(&service).await;
    let other = id(&service
        .sign_up("Lee", "lee@example.com", "Busan", false)
        .await);
    let (status, _) = service
        .send(
            put(
                &service,
                member,
                &edit(member, "Kim Jay", "Seoul", false, reason()),
            )
            .header("x-jaypay-staff", STAFF),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let url = format!("{}/memberships/{member}/changes", service.service);
    let read = |request: RequestBuilder| async {
        let (status, body) = service.send(request).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };

    let by_staff = read(
        service
            .client()
            .get(&url)
            .header("x-jaypay-staff", "operator-park"),
    )
    .await;
    let by_member = read(
        service
            .client()
            .get(&url)
            .header(SITE, "true")
            .header(MEMBER, member.to_string()),
    )
    .await;
    let by_member_naming_staff = read(
        service
            .client()
            .get(&url)
            .header(SITE, "true")
            .header(MEMBER, member.to_string())
            .header("x-jaypay-staff", "operator-park"),
    )
    .await;
    let unmarked = read(service.client().get(&url)).await;

    let changes = by_staff["changes"].as_array().unwrap();
    assert_eq!(by_staff["nextBefore"], Value::Null);
    let summary: Vec<String> = changes
        .iter()
        .map(|change| {
            format!(
                "{} {} {} {} {} {} {} {}",
                change["field"].as_str().unwrap(),
                change["valueBefore"].as_str().unwrap_or("-"),
                change["valueAfter"].as_str().unwrap_or("-"),
                change["changedBy"].as_str().unwrap(),
                change["staff"].as_str().unwrap_or("-"),
                change["reasonCode"].as_str().unwrap_or("-"),
                change["service"].as_str().unwrap_or("-"),
                change["serviceProof"].as_str().unwrap_or("-"),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            format!("NAME Kim Kim Jay STAFF {STAFF} CUSTOMER_REQUEST - -"),
            format!("CORP - false SYSTEM - INSIDE_THE_NETWORK {CALLER} DECLARED"),
            format!("VALID - true SYSTEM - INSIDE_THE_NETWORK {CALLER} DECLARED"),
            format!("ADDRESS - Seoul SYSTEM - INSIDE_THE_NETWORK {CALLER} DECLARED"),
            format!("EMAIL - kim@example.com SYSTEM - INSIDE_THE_NETWORK {CALLER} DECLARED"),
            format!("NAME - Kim SYSTEM - INSIDE_THE_NETWORK {CALLER} DECLARED"),
        ]
    );
    assert_eq!(changes[0]["reason"], "The member called");
    assert_eq!(changes[0]["reference"], "CALL-7");
    assert!(changes[0]["changedAt"].is_string());
    let mut without_staff = by_staff.clone();
    without_staff["changes"][0]["staff"] = Value::Null;
    for member_read in [&by_member, &by_member_naming_staff, &unmarked] {
        assert_eq!(member_read, &without_staff);
    }

    let (_, first) = service
        .send(service.client().get(&url).query(&[("size", "1")]))
        .await;
    assert_eq!(first["changes"].as_array().unwrap().len(), 1);
    assert_eq!(first["nextBefore"], changes[0]["changeId"]);
    let (_, rest) = service
        .send(
            service
                .client()
                .get(&url)
                .query(&[("before", first["nextBefore"].to_string())]),
        )
        .await;
    assert_eq!(rest["changes"].as_array().unwrap().len(), 5);

    for (request, expected, refusal) in [
        (
            service
                .client()
                .get(&url)
                .header(SITE, "true")
                .header(MEMBER, other.to_string()),
            StatusCode::FORBIDDEN,
            "NOT_YOUR_MEMBERSHIP",
        ),
        (
            service.client().get(format!(
                "{}/memberships/{}/changes",
                service.service,
                other + 99
            )),
            StatusCode::NOT_FOUND,
            "MEMBERSHIP_NOT_FOUND",
        ),
        (
            service.client().get(&url).query(&[("size", "0")]),
            StatusCode::BAD_REQUEST,
            "INVALID_PAGE",
        ),
    ] {
        let (status, body) = service.send(request).await;
        assert_eq!(status, expected, "{body}");
        assert_eq!(body["error"], refusal, "{body}");
    }
}

const RECORDED: &[(&str, &str)] = &[
    ("POST", "/memberships"),
    ("PUT", "/memberships/merchants"),
    ("PUT", "/memberships/{id}"),
    ("PUT", "/memberships/{id}/confirmed-bank-account"),
];

#[tokio::test]
async fn every_route_that_changes_a_member_writes_a_row_of_its_history() {
    let service = Membership::start().await;
    let member = kim(&service).await;

    for (method, path) in RECORDED {
        let before: i64 = sqlx::query_scalar("SELECT count(*) FROM membership_change")
            .fetch_one(service.database.pool())
            .await
            .unwrap();
        let url = format!(
            "{}{}",
            service.service,
            path.replace("{id}", &member.to_string())
        );
        let name = format!("Kim {}", before);
        let request = match (*method, *path) {
            ("POST", _) => service.client().post(url).json(&json!({
                "name": name,
                "email": format!("kim-{before}@example.com"),
                "password": password(),
                "address": "Seoul",
            })),
            ("PUT", "/memberships/{id}/confirmed-bank-account") => {
                sqlx::query("UPDATE membership SET is_valid = false WHERE membership_id = $1")
                    .bind(member)
                    .execute(service.database.pool())
                    .await
                    .unwrap();
                service
                    .client()
                    .put(url)
                    .header("x-jaypay-service", "banking-service")
            }
            ("PUT", _) => service
                .client()
                .put(url)
                .header("x-jaypay-staff", STAFF)
                .json(&edit(member, &name, "Seoul", false, reason())),
            (other, _) => panic!("{other} {path} has no request in this test"),
        };
        let (status, body) = service.send(request).await;
        let after: i64 = sqlx::query_scalar("SELECT count(*) FROM membership_change")
            .fetch_one(service.database.pool())
            .await
            .unwrap();

        assert_eq!(status, StatusCode::OK, "{method} {path}: {body}");
        assert!(after > before, "{method} {path} wrote no row");
    }
}

#[tokio::test]
async fn only_a_change_by_a_service_says_how_its_name_was_known() {
    let service = Membership::start().await;
    let insert = |by: &'static str, name: Option<&'static str>, proof: &'static str| {
        sqlx::query(
            "INSERT INTO membership_change \
             (membership_id, field, value_after, changed_by, staff, reason_code, reason, service, service_proof) \
             VALUES (1, 'NAME', 'Kim', $1, $2, 'OTHER', 'Looked', $3, $4)",
        )
        .bind(by)
        .bind((by == "STAFF").then_some(STAFF))
        .bind(name)
        .bind(proof)
        .execute(service.database.pool())
    };

    assert!(insert("SYSTEM", Some(CALLER), "PROVEN").await.is_ok());
    assert!(insert("SYSTEM", Some(CALLER), "SELF").await.is_ok());
    assert!(insert("SYSTEM", Some(CALLER), "TRUSTED").await.is_err());
    assert!(insert("STAFF", None, "DECLARED").await.is_err());
}
