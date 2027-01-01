mod support;

use std::sync::Arc;

use payment_service::AMOUNT_MAX;
use reqwest::{RequestBuilder, StatusCode};
use serde_json::{Value, json};
use support::{Payment, assert_default_error, error, logged, payment};
use tokio::sync::Barrier;
use uuid::Uuid;

const SITE: &str = "x-jaypay-customer-site";
const MEMBER: &str = "x-jaypay-member-id";
const RETURN_URL: &str = "https://shop.example/orders/done";

fn json(request: RequestBuilder, body: String) -> RequestBuilder {
    request
        .header("content-type", "application/json")
        .body(body)
}

async fn issue(service: &Payment, merchant: &str) -> Value {
    let (status, issued) = service
        .send(
            service.by_staff(
                service
                    .client()
                    .post(format!("{}/merchants/{merchant}/api-keys", service.service)),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    issued
}

async fn credential(service: &Payment, merchant: &str) -> String {
    shown(&issue(service, merchant).await)
}

fn shown(issued: &Value) -> String {
    issued["key"].as_str().unwrap().to_owned()
}

fn never_issued(credential: &str) -> String {
    let (prefix, random) = credential.split_at(3);
    format!("{prefix}{}", random.chars().rev().collect::<String>())
}

async fn listed(service: &Payment, merchant: &str) -> Value {
    let (status, keys) = service
        .get(&format!("/merchants/{merchant}/api-keys"))
        .await;
    assert_eq!(status, StatusCode::OK, "{keys}");
    keys["keys"].clone()
}

async fn revoke(service: &Payment, merchant: &str, key_id: &Value) -> (StatusCode, Value) {
    service
        .send(service.by_staff(service.client().delete(format!(
            "{}/merchants/{merchant}/api-keys/{key_id}",
            service.service
        ))))
        .await
}

fn order_id() -> String {
    format!("order-{}", Uuid::new_v4().simple())
}

fn order(order_id: &str, amount: &str, return_url: &str) -> String {
    format!(
        r#"{{"orderId":"{order_id}","amount":{amount},"orderName":"Two cups of coffee","returnUrl":"{return_url}"}}"#
    )
}

async fn open_with(
    service: &Payment,
    credential: Option<&str>,
    body: String,
) -> (StatusCode, Value) {
    let mut request = json(
        service
            .client()
            .post(format!("{}/checkout/sessions", service.service)),
        body,
    );
    if let Some(credential) = credential {
        request = request.bearer_auth(credential);
    }
    service.send(request).await
}

async fn open(service: &Payment, credential: &str, amount: &str) -> Value {
    let (status, session) = open_with(
        service,
        Some(credential),
        order(&order_id(), amount, RETURN_URL),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{session}");
    session
}

fn session_id(session: &Value) -> &str {
    session["sessionId"].as_str().unwrap()
}

async fn read_as_merchant(
    service: &Payment,
    credential: Option<&str>,
    session_id: &str,
) -> (StatusCode, Value) {
    let mut request = service.client().get(format!(
        "{}/checkout/sessions/{session_id}",
        service.service
    ));
    if let Some(credential) = credential {
        request = request.bearer_auth(credential);
    }
    service.send(request).await
}

async fn status_for_merchant(service: &Payment, credential: &str, session_id: &str) -> Value {
    let (status, session) = read_as_merchant(service, Some(credential), session_id).await;
    assert_eq!(status, StatusCode::OK, "{session}");
    session
}

async fn read_as_customer(service: &Payment, session_id: &str) -> (StatusCode, Value) {
    service
        .get(&format!("/payment/checkout/{session_id}"))
        .await
}

fn approval(service: &Payment, session_id: &str, member: &str) -> RequestBuilder {
    json(
        service.client().post(format!(
            "{}/payment/checkout/{session_id}/approve",
            service.service
        )),
        format!(r#"{{"membershipId":"{member}"}}"#),
    )
}

async fn approve(service: &Payment, session_id: &str, member: &str) -> (StatusCode, Value) {
    service.send(approval(service, session_id, member)).await
}

async fn expire(service: &Payment, session_id: &str) {
    let expired = sqlx::query(
        "UPDATE checkout_session SET expires_at = now() - interval '1 second' WHERE session_id = $1",
    )
    .bind(session_id)
    .execute(service.database.pool())
    .await
    .unwrap();
    assert_eq!(expired.rows_affected(), 1);
}

async fn payments_of(service: &Payment, session_id: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM payment WHERE request_id = $1")
        .bind(session_id)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn shows_a_key_once_and_stores_only_its_hash() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;

    let issued = issue(&service, &merchant).await;
    let credential = shown(&issued);

    assert!(credential.starts_with("jp_"), "{issued}");
    assert_eq!(credential.len(), 3 + 64, "{issued}");
    assert_eq!(issued["prefix"], credential[..11]);
    assert!(issued["createdAt"].is_string(), "{issued}");
    assert_ne!(credential, self::credential(&service, &merchant).await);

    let keys = listed(&service, &merchant).await;
    assert_eq!(keys.as_array().unwrap().len(), 2);
    assert_eq!(keys[1]["keyId"], issued["keyId"]);
    assert_eq!(keys[1]["prefix"], issued["prefix"]);
    assert_eq!(keys[1]["createdAt"], issued["createdAt"]);
    assert_eq!(keys[1]["revokedAt"], Value::Null);
    assert_eq!(keys[1]["scopes"], json!(["CHECKOUT", "READ", "REFUND"]));
    assert_eq!(keys[1].as_object().unwrap().len(), 5, "{keys}");
    assert!(!keys.to_string().contains(&credential[11..]), "{keys}");

    let stored: (bool, String) = sqlx::query_as(
        "SELECT key_hash = sha256(convert_to($1, 'UTF8')), merchant_api_key::text \
         FROM merchant_api_key WHERE key_id = $2",
    )
    .bind(&credential)
    .bind(issued["keyId"].as_i64().unwrap())
    .fetch_one(service.database.pool())
    .await
    .unwrap();
    assert!(stored.0);
    assert!(!stored.1.contains(&credential[11..]), "{}", stored.1);
}

#[tokio::test]
async fn takes_the_key_of_a_merchant_and_refuses_a_missing_an_unknown_and_a_revoked_one() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let issued = issue(&service, &merchant).await;
    let credential = shown(&issued);
    let other = self::credential(&service, &merchant).await;

    let session = open(&service, &credential, "3000").await;
    assert_eq!(session["merchantId"], merchant.as_str());

    for refused in [
        None,
        Some(never_issued(&credential)),
        Some("not-a-key".to_owned()),
        Some(String::new()),
    ] {
        let (status, answer) = open_with(
            &service,
            refused.as_deref(),
            order(&order_id(), "3000", RETURN_URL),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{refused:?} {answer}");
        assert_eq!(error(&answer), "INVALID_API_KEY", "{refused:?}");
    }
    let (status, _) = service
        .send(
            json(
                service
                    .client()
                    .post(format!("{}/checkout/sessions", service.service)),
                order(&order_id(), "3000", RETURN_URL),
            )
            .header("authorization", format!("Basic {credential}")),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, revoked) = revoke(&service, &merchant, &issued["keyId"]).await;
    assert_eq!(status, StatusCode::OK, "{revoked}");
    assert!(revoked["revokedAt"].is_string(), "{revoked}");
    assert_eq!(revoked["prefix"], issued["prefix"]);

    let (status, answer) = open_with(
        &service,
        Some(&credential),
        order(&order_id(), "3000", RETURN_URL),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
    assert_eq!(error(&answer), "INVALID_API_KEY");
    let (status, answer) =
        read_as_merchant(&service, Some(&credential), session_id(&session)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");

    let (status, again) = revoke(&service, &merchant, &issued["keyId"]).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["revokedAt"], revoked["revokedAt"]);
    assert_eq!(
        listed(&service, &merchant).await[1]["revokedAt"],
        revoked["revokedAt"]
    );
    open(&service, &other, "3000").await;
}

#[tokio::test]
async fn a_merchant_replaces_a_key_without_a_gap() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let path = format!("{}/merchants/{merchant}/api-keys", service.service);
    let as_merchant =
        |request: RequestBuilder| request.header(SITE, "true").header(MEMBER, &merchant);
    let scopes = r#"{"scopes":["CHECKOUT"]}"#.to_owned();

    let (status, first) = service
        .send(as_merchant(json(
            service.client().post(&path),
            scopes.clone(),
        )))
        .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let before = open(&service, &shown(&first), "3000").await;

    let (status, second) = service
        .send(as_merchant(json(service.client().post(&path), scopes)))
        .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_ne!(shown(&second), shown(&first));

    let between = open(&service, &shown(&second), "4000").await;
    for credential in [shown(&first), shown(&second)] {
        for session in [&before, &between] {
            status_for_merchant(&service, &credential, session_id(session)).await;
        }
        open(&service, &credential, "5000").await;
    }
    let keys = listed(&service, &merchant).await;
    assert_eq!(keys.as_array().unwrap().len(), 2, "{keys}");
    assert!(
        keys.as_array()
            .unwrap()
            .iter()
            .all(|key| key["revokedAt"].is_null())
    );

    let (status, revoked) = service
        .send(as_merchant(
            service
                .client()
                .delete(format!("{path}/{}", first["keyId"])),
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{revoked}");

    let (status, answer) = open_with(
        &service,
        Some(&shown(&first)),
        order(&order_id(), "3000", RETURN_URL),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
    assert_eq!(error(&answer), "INVALID_API_KEY");
    for session in [&before, &between] {
        let read = status_for_merchant(&service, &shown(&second), session_id(session)).await;
        assert_eq!(read["status"], "OPEN");
    }
    open(&service, &shown(&second), "6000").await;

    let (status, changes) = service
        .send(as_merchant(service.client().get(format!(
            "{}/merchants/{merchant}/api-key-changes",
            service.service
        ))))
        .await;
    assert_eq!(status, StatusCode::OK, "{changes}");
    let recorded: Vec<(Value, Value, Value)> = changes["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| {
            (
                change["keyId"].clone(),
                change["action"].clone(),
                change["changedBy"].clone(),
            )
        })
        .collect();
    assert_eq!(
        recorded,
        vec![
            (first["keyId"].clone(), "REVOKED".into(), "MEMBER".into()),
            (second["keyId"].clone(), "ISSUED".into(), "MEMBER".into()),
            (first["keyId"].clone(), "ISSUED".into(), "MEMBER".into()),
        ],
        "{changes}"
    );
    let written = changes.to_string();
    assert!(!written.contains(&shown(&first)) && !written.contains(&shown(&second)));
}

#[tokio::test]
async fn a_key_belongs_to_a_corporate_member_and_only_that_merchant_revokes_it() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let other_merchant = service.merchant().await;
    let member = service.jaypay.member_with_balance(0);
    let issued = issue(&service, &merchant).await;

    for (not_a_merchant, status, code) in [
        (member.as_str(), StatusCode::NOT_FOUND, "MERCHANT_NOT_FOUND"),
        (
            "not-a-number",
            StatusCode::BAD_REQUEST,
            "INVALID_MERCHANT_ID",
        ),
    ] {
        let (answered, answer) = service
            .send(service.by_staff(service.client().post(format!(
                "{}/merchants/{not_a_merchant}/api-keys",
                service.service
            ))))
            .await;
        assert_eq!(answered, status, "{answer}");
        assert_eq!(error(&answer), code);
    }

    for key_id in [
        issued["keyId"].clone(),
        Value::from(987654),
        Value::from("x"),
    ] {
        let (status, answer) = revoke(&service, &other_merchant, &key_id).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{key_id} {answer}");
        assert_eq!(error(&answer), "API_KEY_NOT_FOUND");
    }
    assert_eq!(
        listed(&service, &merchant).await[0]["revokedAt"],
        Value::Null
    );
    assert_eq!(
        listed(&service, &other_merchant).await,
        Value::Array(vec![])
    );

    let path = format!("{}/merchants/{merchant}/api-keys", service.service);
    for request in [
        service.client().post(&path),
        service.client().get(&path),
        service
            .client()
            .delete(format!("{path}/{}", issued["keyId"])),
    ] {
        let (status, answer) = service
            .send(request.header(SITE, "true").header(MEMBER, &other_merchant))
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error(&answer), "NOT_YOUR_MEMBERSHIP");
    }
    let (status, own) = service
        .send(
            service
                .client()
                .get(&path)
                .header(SITE, "true")
                .header(MEMBER, &merchant),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{own}");
    assert_eq!(own["keys"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn logs_neither_a_key_nor_its_hash() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payer = service.jaypay.member_with_balance(10000);

    let (stored_hash, output) = logged(async {
        let issued = issue(&service, &merchant).await;
        let credential = shown(&issued);
        let session = open(&service, &credential, "3000").await;
        approve(&service, session_id(&session), &payer).await;
        open_with(
            &service,
            Some(&never_issued(&credential)),
            order(&order_id(), "3000", RETURN_URL),
        )
        .await;
        let stored_hash: String = sqlx::query_scalar(
            "SELECT encode(key_hash, 'hex') FROM merchant_api_key WHERE key_id = $1",
        )
        .bind(issued["keyId"].as_i64().unwrap())
        .fetch_one(service.database.pool())
        .await
        .unwrap();
        revoke(&service, &merchant, &issued["keyId"]).await;
        open_with(
            &service,
            Some(&credential),
            order(&order_id(), "3000", RETURN_URL),
        )
        .await;
        service.database.pool().close().await;
        let (status, _) = open_with(
            &service,
            Some(&credential),
            order(&order_id(), "3000", RETURN_URL),
        )
        .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        let (status, _) = service
            .send(
                service.by_staff(
                    service
                        .client()
                        .post(format!("{}/merchants/{merchant}/api-keys", service.service)),
                ),
            )
            .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        (stored_hash, credential)
    })
    .await;
    let (stored_hash, credential) = stored_hash;

    let lines = output.lines();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("The payment store failed")),
        "{lines:?}"
    );
    for line in lines {
        assert!(!line.contains(&credential[3..]), "{line}");
        assert!(!line.contains(&credential[11..]), "{line}");
        assert!(!line.contains(&stored_hash), "{line}");
    }
}

#[tokio::test]
async fn opens_one_session_for_an_order_of_a_merchant() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let other_merchant = service.merchant().await;
    let credential = credential(&service, &merchant).await;
    let other = self::credential(&service, &other_merchant).await;
    let order_id = order_id();

    let (status, session) = open_with(
        &service,
        Some(&credential),
        order(&order_id, "3000", RETURN_URL),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{session}");
    assert_eq!(session["status"], "OPEN");
    assert_eq!(session["merchantId"], merchant.as_str());
    assert_eq!(session["orderId"], order_id.as_str());
    assert_eq!(session["orderName"], "Two cups of coffee");
    assert_eq!(session["amount"], 3000);
    assert_eq!(session["returnUrl"], RETURN_URL);
    assert_eq!(session["paymentId"], Value::Null);
    assert_eq!(session["paymentPublicId"], Value::Null);
    assert!(session["createdAt"].is_string(), "{session}");
    assert!(session["expiresAt"].is_string(), "{session}");
    assert_eq!(session["paymentStatus"], Value::Null);
    assert_eq!(session.as_object().unwrap().len(), 12, "{session}");
    let id = session_id(&session);
    assert!(id.starts_with("cs_"), "{id}");
    assert_eq!(id.len(), 3 + 32, "{id}");
    let lives_fifteen_minutes: bool = sqlx::query_scalar(
        "SELECT expires_at - created_at = interval '15 minutes' FROM checkout_session WHERE session_id = $1",
    )
    .bind(id)
    .fetch_one(service.database.pool())
    .await
    .unwrap();
    assert!(lives_fifteen_minutes);

    let (status, again) = open_with(
        &service,
        Some(&credential),
        order(&order_id, "3000", RETURN_URL),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again, session);

    let (status, elsewhere) = open_with(
        &service,
        Some(&credential),
        order(&order_id, "3000", "https://shop.example/elsewhere"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{elsewhere}");
    assert_eq!(error(&elsewhere), "ORDER_ID_REUSED");
    let (status, renamed) = open_with(
        &service,
        Some(&credential),
        order(&order_id, "3000", RETURN_URL).replace("Two cups of coffee", "Three cups of coffee"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{renamed}");
    assert_eq!(error(&renamed), "ORDER_ID_REUSED");

    let (status, answer) = open_with(
        &service,
        Some(&credential),
        order(&order_id, "3001", RETURN_URL),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "ORDER_ID_REUSED");

    let (status, theirs) =
        open_with(&service, Some(&other), order(&order_id, "3001", RETURN_URL)).await;
    assert_eq!(status, StatusCode::OK, "{theirs}");
    assert_ne!(session_id(&theirs), id);
    assert_eq!(theirs["merchantId"], other_merchant.as_str());
    assert_eq!(
        service.count("SELECT count(*) FROM checkout_session").await,
        2
    );
    assert_ne!(session_id(&open(&service, &credential, "3000").await), id);
}

#[tokio::test]
async fn refuses_a_session_with_a_field_it_cannot_take() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let credential = credential(&service, &merchant).await;

    for return_url in [
        "http://shop.example/done",
        "http://localhost.shop.example/done",
        "http://localhost@shop.example/done",
        "http://127.0.0.1.shop.example/done",
        "http://127.0.0.10/done",
        "http://localhost:port/done",
        "https://",
        "https:///done",
        "https://user@shop.example/done",
        "https://shop.example\\\\@other.example/done",
        "https://shop.example/a b",
        "javascript:alert(1)",
        "//shop.example/done",
        "/done",
        "ftp://shop.example/done",
        "",
    ] {
        let (status, answer) = open_with(
            &service,
            Some(&credential),
            order(&order_id(), "3000", return_url),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{return_url} {answer}");
        assert_eq!(error(&answer), "INVALID_RETURN_URL", "{return_url}");
    }
    let too_long = format!("https://shop.example/{}", "a".repeat(2048));
    let (status, answer) = open_with(
        &service,
        Some(&credential),
        order(&order_id(), "3000", &too_long),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");

    for return_url in [
        "https://shop.example",
        "https://shop.example:8443/orders/7?paid=1#top",
        "HTTPS://SHOP.EXAMPLE/done",
        "http://localhost",
        "http://localhost:5173/done",
        "http://127.0.0.1:3000/done?order=7",
        "http://127.0.0.1",
    ] {
        let (status, answer) = open_with(
            &service,
            Some(&credential),
            order(&order_id(), "3000", return_url),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{return_url} {answer}");
        assert_eq!(answer["returnUrl"], return_url);
    }

    let above = (AMOUNT_MAX + 1).to_string();
    for amount in ["0", "-1", "1.5", above.as_str(), "null", "\"many\""] {
        let (status, answer) = open_with(
            &service,
            Some(&credential),
            order(&order_id(), amount, RETURN_URL),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{amount} {answer}");
        assert!(
            ["INVALID_AMOUNT", "INVALID_REQUEST"].contains(&error(&answer)),
            "{amount} {answer}"
        );
    }
    let (status, largest) = open_with(
        &service,
        Some(&credential),
        order(&order_id(), &AMOUNT_MAX.to_string(), RETURN_URL),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{largest}");

    for (body, code) in [
        (order("has spaces", "3000", RETURN_URL), "INVALID_ORDER_ID"),
        (order("", "3000", RETURN_URL), "INVALID_ORDER_ID"),
        (
            order(&"x".repeat(65), "3000", RETURN_URL),
            "INVALID_ORDER_ID",
        ),
        (
            format!(
                r#"{{"orderId":"{}","amount":3000,"orderName":"  ","returnUrl":"{RETURN_URL}"}}"#,
                order_id()
            ),
            "INVALID_ORDER_NAME",
        ),
        (
            format!(
                r#"{{"orderId":"{}","amount":3000,"orderName":"{}","returnUrl":"{RETURN_URL}"}}"#,
                order_id(),
                "n".repeat(101)
            ),
            "INVALID_ORDER_NAME",
        ),
        (
            format!(
                r#"{{"orderId":"{}","amount":3000,"returnUrl":"{RETURN_URL}"}}"#,
                order_id()
            ),
            "INVALID_ORDER_NAME",
        ),
        ("[]".to_owned(), "INVALID_REQUEST"),
    ] {
        let (status, answer) = open_with(&service, Some(&credential), body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} {answer}");
        assert_eq!(error(&answer), code, "{body}");
    }
    let (status, answer) = service
        .send(
            service
                .client()
                .post(format!("{}/checkout/sessions", service.service))
                .bearer_auth(&credential)
                .body(order(&order_id(), "3000", RETURN_URL)),
        )
        .await;
    assert_default_error(
        &answer,
        StatusCode::UNSUPPORTED_MEDIA_TYPE.as_u16(),
        "Unsupported Media Type",
        "/checkout/sessions",
    );
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn a_merchant_reads_only_its_own_sessions() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let other_merchant = service.merchant().await;
    let credential = credential(&service, &merchant).await;
    let other = self::credential(&service, &other_merchant).await;
    let session = open(&service, &credential, "3000").await;
    let id = session_id(&session);

    assert_eq!(
        status_for_merchant(&service, &credential, id).await,
        session
    );

    let never_opened = format!("cs_{}", Uuid::new_v4().simple());
    for (credential, id) in [
        (&other, id),
        (&credential, never_opened.as_str()),
        (&credential, "not-a-session"),
    ] {
        let (status, answer) = read_as_merchant(&service, Some(credential), id).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{id} {answer}");
        assert_eq!(error(&answer), "SESSION_NOT_FOUND");
    }
    let (status, answer) = read_as_merchant(&service, None, id).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
    assert_eq!(error(&answer), "INVALID_API_KEY");

    let (status, page) = read_as_customer(&service, id).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page, session);
    for unknown in [never_opened.as_str(), "not-a-session"] {
        let (status, answer) = read_as_customer(&service, unknown).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{unknown} {answer}");
        assert_eq!(error(&answer), "SESSION_NOT_FOUND");
        let (status, answer) = approve(&service, unknown, "7").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{unknown} {answer}");
        assert_eq!(error(&answer), "SESSION_NOT_FOUND");
    }
}

#[tokio::test]
async fn an_approved_session_takes_the_price_once_and_reads_paid() {
    let service = Payment::start().await;
    let merchant = service.merchant_with_account("jaybank", "100-1").await;
    let payer = service.jaypay.member_with_balance(10000);
    let credential = credential(&service, &merchant).await;
    let session = open(&service, &credential, "3000").await;
    let id = session_id(&session);

    let (status, paid) = approve(&service, id, &payer).await;

    assert_eq!(status, StatusCode::OK, "{paid}");
    assert_eq!(paid["status"], "PAID");
    assert_eq!(paid["returnUrl"], RETURN_URL);
    assert_eq!(paid["sessionId"], id);
    let payment_id = paid["paymentId"].as_i64().unwrap();
    assert_eq!(service.jaypay.balance(&payer), 7000);

    let (status, again) = approve(&service, id, &payer).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again, paid);
    assert_eq!(service.jaypay.balance(&payer), 7000);
    assert_eq!(payments_of(&service, id).await, 1);
    assert_eq!(service.count("SELECT count(*) FROM payment").await, 1);
    let debits = service.jaypay.with(|ledger| ledger.debits.clone());
    assert_eq!(debits.len(), 1);
    assert_eq!(debits[0]["merchantId"], merchant.as_str());
    assert_eq!(debits[0]["amount"], 3000);
    assert_eq!(debits[0]["fee"], 75);

    assert_eq!(status_for_merchant(&service, &credential, id).await, paid);
    assert_eq!(read_as_customer(&service, id).await.1, paid);
    let (_, history) = service.get(&format!("/payment/history/{payer}")).await;
    assert_eq!(history["payments"][0]["paymentId"], payment_id);
    assert_eq!(history["payments"][0]["franchiseId"], merchant.as_str());
    assert_eq!(history["payments"][0]["paymentStatus"], "PAID");
    assert!(history["payments"][0]["publicId"].is_string(), "{history}");
    assert_eq!(
        paid["paymentPublicId"], history["payments"][0]["publicId"],
        "{paid}"
    );

    expire(&service, id).await;
    assert_eq!(
        status_for_merchant(&service, &credential, id).await["status"],
        "PAID"
    );
    assert_eq!(approve(&service, id, &payer).await.1["status"], "PAID");
    service.settle().await;
    assert_eq!(service.status_of(payment_id).await, "SETTLED");
    assert_eq!(
        status_for_merchant(&service, &credential, id).await["status"],
        "PAID"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn approvals_at_the_same_moment_take_the_price_once() {
    const APPROVALS: usize = 16;
    let service = Arc::new(Payment::start().await);
    let merchant = service.merchant().await;
    let payer = service.jaypay.member_with_balance(10000);
    let credential = credential(&service, &merchant).await;
    let session = open(&service, &credential, "3000").await;
    let id = session_id(&session).to_owned();
    let start = Arc::new(Barrier::new(APPROVALS));

    let mut pending = Vec::new();
    for _ in 0..APPROVALS {
        let (service, start, id, payer) =
            (service.clone(), start.clone(), id.clone(), payer.clone());
        pending.push(tokio::spawn(async move {
            start.wait().await;
            approve(&service, &id, &payer).await
        }));
    }
    let mut payment_ids = Vec::new();
    for answer in pending {
        let (status, paid) = answer.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{paid}");
        assert_eq!(paid["status"], "PAID");
        payment_ids.push(paid["paymentId"].as_i64().unwrap());
    }

    payment_ids.dedup();
    assert_eq!(payment_ids.len(), 1);
    assert_eq!(service.jaypay.balance(&payer), 7000);
    assert_eq!(service.count("SELECT count(*) FROM payment").await, 1);
}

#[tokio::test]
async fn an_expired_session_reads_expired_and_takes_no_approval() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payer = service.jaypay.member_with_balance(10000);
    let credential = credential(&service, &merchant).await;
    let session = open(&service, &credential, "3000").await;
    let id = session_id(&session);

    expire(&service, id).await;

    assert_eq!(
        status_for_merchant(&service, &credential, id).await["status"],
        "EXPIRED"
    );
    assert_eq!(read_as_customer(&service, id).await.1["status"], "EXPIRED");
    let (status, answer) = approve(&service, id, &payer).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "SESSION_EXPIRED");
    assert_eq!(service.jaypay.balance(&payer), 10000);
    assert_eq!(payments_of(&service, id).await, 0);
    let (status, same_order) = open_with(
        &service,
        Some(&credential),
        order(session["orderId"].as_str().unwrap(), "3000", RETURN_URL),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(same_order["sessionId"], id);
    assert_eq!(same_order["status"], "EXPIRED");
}

#[tokio::test]
async fn a_balance_below_the_amount_fails_the_session_for_good() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payer = service.jaypay.member_with_balance(2999);
    let credential = credential(&service, &merchant).await;
    let session = open(&service, &credential, "3000").await;
    let id = session_id(&session);

    let (status, failed) = approve(&service, id, &payer).await;

    assert_eq!(status, StatusCode::OK, "{failed}");
    assert_eq!(failed["status"], "FAILED");
    assert_eq!(failed["returnUrl"], RETURN_URL);
    assert!(failed["paymentId"].is_i64(), "{failed}");
    assert_eq!(service.jaypay.balance(&payer), 2999);
    assert_eq!(
        status_for_merchant(&service, &credential, id).await["status"],
        "FAILED"
    );

    service
        .jaypay
        .with(|ledger| ledger.balances.insert(payer.clone(), 10000));
    let (status, again) = approve(&service, id, &payer).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again, failed);
    assert_eq!(service.jaypay.balance(&payer), 10000);
    assert_eq!(payments_of(&service, id).await, 1);

    let next = open(&service, &credential, "3000").await;
    let (_, paid) = approve(&service, session_id(&next), &payer).await;
    assert_eq!(paid["status"], "PAID");
    assert_eq!(service.jaypay.balance(&payer), 7000);
}

#[tokio::test]
async fn a_debit_without_an_answer_leaves_the_session_open_until_the_sweep_finishes_it() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payer = service.jaypay.member_with_balance(10000);
    let credential = credential(&service, &merchant).await;
    let session = open(&service, &credential, "3000").await;
    let id = session_id(&session);
    service
        .jaypay
        .with(|ledger| ledger.lose_next_debit_answer.insert(payer.clone()));

    let (status, answer) = approve(&service, id, &payer).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(error(&answer), "PAYMENT_NOT_CONFIRMED");
    expire(&service, id).await;
    let pending = status_for_merchant(&service, &credential, id).await;
    assert_eq!(pending["status"], "OPEN");
    assert!(pending["paymentId"].is_i64(), "{pending}");

    service.sweep().await;

    let paid = status_for_merchant(&service, &credential, id).await;
    assert_eq!(paid["status"], "PAID");
    assert_eq!(paid["paymentId"], pending["paymentId"]);
    assert_eq!(service.jaypay.balance(&payer), 7000);
    assert_eq!(approve(&service, id, &payer).await.1, paid);
    assert_eq!(service.jaypay.balance(&payer), 7000);
}

#[tokio::test]
async fn an_approval_of_a_session_whose_payment_is_being_closed_takes_nothing() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payer = service.jaypay.member_with_balance(10000);
    let credential = credential(&service, &merchant).await;
    let session = open(&service, &credential, "3000").await;
    let id = session_id(&session);
    service
        .jaypay
        .with(|ledger| ledger.money_silent.insert(payer.clone()));
    approve(&service, id, &payer).await;
    for _ in 0..3 {
        service.sweep().await;
    }
    let pending = status_for_merchant(&service, &credential, id).await;
    let (_, closed) = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/payment/reviews/{}/close",
                    service.service, pending["paymentId"]
                ))
                .header("x-jaypay-staff", "operator-1")
                .json(&json!({"reasonCode": "OTHER", "reason": "Looked at it"})),
        )
        .await;
    service
        .jaypay
        .with(|ledger| ledger.money_silent.remove(&payer));

    let (status, answer) = approve(&service, id, &payer).await;

    assert_eq!(error(&closed), "VOID_NOT_CONFIRMED");
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "PAYMENT_BEING_CLOSED");
    assert_eq!(service.jaypay.balance(&payer), 10000);
}

#[tokio::test]
async fn only_the_member_who_is_signed_in_approves_and_only_one_member_pays() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payer = service.jaypay.member_with_balance(10000);
    let other = service.jaypay.member_with_balance(10000);
    let credential = credential(&service, &merchant).await;
    let session = open(&service, &credential, "3000").await;
    let id = session_id(&session);

    let (status, answer) = service
        .send(
            approval(&service, id, &payer)
                .header(SITE, "true")
                .header(MEMBER, &other),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(error(&answer), "NOT_YOUR_MEMBERSHIP");
    let (status, answer) = service
        .send(
            json(
                service
                    .client()
                    .post(format!("{}/payment/checkout/{id}/approve", service.service)),
                "{}".to_owned(),
            )
            .header(SITE, "true")
            .header(MEMBER, &payer),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    for (body, code) in [
        ("{}", "INVALID_PAYER"),
        (r#"{"membershipId":"x"}"#, "INVALID_PAYER"),
    ] {
        let (status, answer) = service
            .send(json(
                service
                    .client()
                    .post(format!("{}/payment/checkout/{id}/approve", service.service)),
                body.to_owned(),
            ))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(error(&answer), code);
    }
    assert_eq!(payments_of(&service, id).await, 0);

    let (status, paid) = service
        .send(
            approval(&service, id, &payer)
                .header(SITE, "true")
                .header(MEMBER, &payer),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{paid}");
    assert_eq!(paid["status"], "PAID");

    let (status, answer) = approve(&service, id, &other).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "SESSION_ALREADY_APPROVED");
    assert_eq!(service.jaypay.balance(&other), 10000);
    assert_eq!(service.jaypay.balance(&payer), 7000);
}

#[tokio::test]
async fn a_member_who_is_not_valid_approves_nothing_and_pays_the_open_session_once_it_is_valid() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payer = service.jaypay.member_with_balance(10000);
    let credential = credential(&service, &merchant).await;
    let session = open(&service, &credential, "3000").await;
    let id = session_id(&session);
    service
        .jaypay
        .with(|ledger| ledger.invalid.insert(payer.clone()));

    let (status, refused) = approve(&service, id, &payer).await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(error(&refused), "INVALID_PAYER");
    assert_eq!(
        refused["message"],
        "The paying member does not exist or is not valid. A member is valid once it has registered a bank account."
    );
    assert_eq!(payments_of(&service, id).await, 0);
    assert_eq!(service.jaypay.balance(&payer), 10000);
    assert_eq!(
        status_for_merchant(&service, &credential, id).await["status"],
        "OPEN"
    );

    service.jaypay.with(|ledger| ledger.invalid.remove(&payer));
    let (status, paid) = approve(&service, id, &payer).await;

    assert_eq!(status, StatusCode::OK, "{paid}");
    assert_eq!(paid["status"], "PAID");
    assert_eq!(payments_of(&service, id).await, 1);
    assert_eq!(service.jaypay.balance(&payer), 7000);
}

#[tokio::test]
async fn a_merchant_that_is_switched_off_opens_no_session_and_takes_no_approval() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payer = service.jaypay.member_with_balance(10000);
    let credential = credential(&service, &merchant).await;
    let session = open(&service, &credential, "3000").await;
    let id = session_id(&session);
    let (status, _) = service
        .change_merchant(
            &format!("/merchants/{merchant}"),
            r#"{"feeRateBasisPoints":100,"merchantStatus":"SUSPENDED"}"#,
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, answer) = open_with(
        &service,
        Some(&credential),
        order(&order_id(), "3000", RETURN_URL),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(error(&answer), "MERCHANT_SUSPENDED");
    let (status, answer) = approve(&service, id, &payer).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(error(&answer), "MERCHANT_SUSPENDED");
    assert_eq!(service.jaypay.balance(&payer), 10000);
    assert_eq!(
        status_for_merchant(&service, &credential, id).await["status"],
        "OPEN"
    );

    service
        .change_merchant(
            &format!("/merchants/{merchant}"),
            r#"{"feeRateBasisPoints":100,"merchantStatus":"ACTIVE"}"#,
        )
        .await;
    let (_, paid) = approve(&service, id, &payer).await;
    assert_eq!(paid["status"], "PAID");
    assert_eq!(service.jaypay.balance(&payer), 7000);
}

#[tokio::test]
async fn a_payment_of_something_else_under_the_id_of_a_session_does_not_pay_it() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let accomplice = service.merchant().await;
    let payer = service.jaypay.member_with_balance(10000);
    let credential = credential(&service, &merchant).await;
    let cheaper = open(&service, &credential, "3000").await;
    let elsewhere = open(&service, &credential, "3000").await;

    service
        .pay(&payment(session_id(&cheaper), &payer, &merchant, "1"))
        .await;
    service
        .pay(&payment(
            session_id(&elsewhere),
            &payer,
            &accomplice,
            "3000",
        ))
        .await;

    for session in [&cheaper, &elsewhere] {
        let id = session_id(session);
        let read = status_for_merchant(&service, &credential, id).await;
        assert_eq!(read["status"], "FAILED", "{read}");
        assert_eq!(read["paymentId"], Value::Null, "{read}");
        let (status, answer) = approve(&service, id, &payer).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(error(&answer), "SESSION_ALREADY_APPROVED");
    }
    assert_eq!(service.jaypay.balance(&payer), 10000 - 1 - 3000);
}
