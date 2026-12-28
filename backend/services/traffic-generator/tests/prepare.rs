use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};

use axum::{
    Form, Json, Router,
    extract::{Path, Query, State},
    http::{
        HeaderMap, StatusCode,
        header::{AUTHORIZATION, LOCATION},
    },
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Url;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use traffic_generator::{
    adapter::{
        gateway::{Gateway, Staff},
        sign_in::Realm,
    },
    application::Site,
};
use uuid::Uuid;

const OUTSIDE: &str = "http://site.example:8090";
const SHOP: &str = "traffic-shop@example.com";
const OPERATOR: &str = "operator";

#[derive(Default)]
struct Stack {
    members: BTreeMap<String, String>,
    corporate: Vec<String>,
    accounts: BTreeMap<String, String>,
    admissions: BTreeMap<String, Value>,
    admission_answers: Option<(StatusCode, Value)>,
    asked: Vec<String>,
}

type Shared = Arc<Mutex<Stack>>;
type Fields = HashMap<String, String>;

fn signed_in(stack: &Stack, headers: &HeaderMap) -> Option<String> {
    let token = headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")?;
    let claims: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?).ok()?;
    let subject = claims["sub"].as_str()?;
    if subject == OPERATOR {
        return Some(OPERATOR.to_owned());
    }
    stack.members.get(subject).cloned()
}

async fn auth(Path(realm): Path<String>, Query(query): Query<Fields>) -> Html<String> {
    Html(format!(
        r#"<html><form id="kc-form-login" action="{OUTSIDE}/realms/{realm}/login-actions/authenticate?state={}&amp;redirect_uri={}" method="post"></form></html>"#,
        query["state"], query["redirect_uri"]
    ))
}

async fn authenticate(
    State(stack): State<Shared>,
    Query(query): Query<Fields>,
    Form(form): Form<Fields>,
) -> Response {
    let stack = stack.lock().unwrap();
    let username = &form["username"];
    if username != OPERATOR && !stack.members.contains_key(username) {
        return Html("<span id=\"input-error-username\">Invalid</span>").into_response();
    }
    let location = format!(
        "{}?state={}&code={username}",
        query["redirect_uri"], query["state"]
    );
    (StatusCode::FOUND, [(LOCATION, location)]).into_response()
}

async fn token(State(stack): State<Shared>, Form(form): Form<Fields>) -> Json<Value> {
    let stack = stack.lock().unwrap();
    let subject = &form["code"];
    let claims = match stack.members.get(subject) {
        Some(member) => json!({"sub": subject, "membership_id": member}),
        None => json!({"sub": subject}),
    };
    let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
    Json(json!({
        "access_token": format!("{}.{}.signature", part(&json!({"alg": "none"})), part(&claims))
    }))
}

async fn sign_up(State(stack): State<Shared>, Json(body): Json<Value>) -> Response {
    let mut stack = stack.lock().unwrap();
    stack.asked.push("sign-up".to_owned());
    let email = body["email"].as_str().unwrap().to_owned();
    if stack.members.contains_key(&email) {
        return (StatusCode::CONFLICT, Json(json!({"error": "EMAIL_TAKEN"}))).into_response();
    }
    let member = (stack.members.len() + 41).to_string();
    stack.members.insert(email, member.clone());
    Json(json!({"membershipId": member})).into_response()
}

async fn member(
    State(stack): State<Shared>,
    Path(member): Path<String>,
    headers: HeaderMap,
) -> Response {
    let stack = stack.lock().unwrap();
    if signed_in(&stack, &headers).as_deref() != Some(OPERATOR) {
        return StatusCode::FORBIDDEN.into_response();
    }
    Json(json!({"membershipId": member, "corp": stack.corporate.contains(&member)})).into_response()
}

async fn change_member(
    State(stack): State<Shared>,
    Path(member): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let mut stack = stack.lock().unwrap();
    if signed_in(&stack, &headers).as_deref() != Some(OPERATOR) || body["corp"] != true {
        return StatusCode::FORBIDDEN.into_response();
    }
    stack.asked.push(format!("corporate {member}"));
    stack.corporate.push(member.clone());
    Json(json!({"membershipId": member, "corp": true})).into_response()
}

async fn account(
    State(stack): State<Shared>,
    Path(member): Path<String>,
    headers: HeaderMap,
) -> Response {
    let stack = stack.lock().unwrap();
    if signed_in(&stack, &headers).as_ref() != Some(&member) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match stack.accounts.get(&member) {
        Some(number) => Json(json!({"bankAccountNumber": number})).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn register(
    State(stack): State<Shared>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let mut stack = stack.lock().unwrap();
    let member = body["membershipId"].as_str().unwrap().to_owned();
    if signed_in(&stack, &headers).as_ref() != Some(&member) {
        return StatusCode::FORBIDDEN.into_response();
    }
    stack.asked.push(format!("account {member}"));
    stack.accounts.insert(
        member,
        body["bankAccountNumber"].as_str().unwrap().to_owned(),
    );
    Json(json!({})).into_response()
}

async fn admit(
    State(stack): State<Shared>,
    Path(member): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let mut stack = stack.lock().unwrap();
    if signed_in(&stack, &headers).as_ref() != Some(&member) {
        return StatusCode::FORBIDDEN.into_response();
    }
    stack.asked.push(format!("admission {member}"));
    if let Some((status, answer)) = stack.admission_answers.clone() {
        return (status, Json(answer)).into_response();
    }
    if !stack.corporate.contains(&member) || !stack.accounts.contains_key(&member) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "INVALID_MERCHANT"})),
        )
            .into_response();
    }
    match stack.admissions.get(&member) {
        Some(earlier) if *earlier != body => {
            return (
                StatusCode::CONFLICT,
                Json(json!({"error": "MERCHANT_ALREADY_ADMITTED"})),
            )
                .into_response();
        }
        _ => stack.admissions.insert(member.clone(), body),
    };
    Json(json!({"merchantId": member})).into_response()
}

async fn site() -> (Gateway, Shared) {
    let stack = Shared::default();
    let routes = Router::new()
        .route("/realms/{realm}/protocol/openid-connect/auth", get(auth))
        .route(
            "/realms/{realm}/login-actions/authenticate",
            post(authenticate),
        )
        .route("/realms/{realm}/protocol/openid-connect/token", post(token))
        .route("/api/membership/memberships", post(sign_up))
        .route(
            "/api/membership/memberships/{member}",
            get(member).put(change_member),
        )
        .route("/api/banking/banking/account/{member}", get(account))
        .route("/api/banking/banking/account/register", post(register))
        .route("/api/payment/merchants/{member}/admission", put(admit))
        .with_state(stack.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let inside = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let realm = |name, client_id| Realm {
        inside: inside.clone(),
        outside: Url::parse(OUTSIDE).unwrap(),
        name,
        client_id,
    };
    let gateway = Gateway::new(
        realm("customer", "jaypay-customer-site"),
        Uuid::new_v4().to_string(),
        Staff {
            realm: realm("staff", "jaypay-admin-console"),
            username: OPERATOR.to_owned(),
            credential: Uuid::new_v4().to_string(),
        },
    )
    .unwrap();
    (gateway, stack)
}

fn shop_of(stack: &Shared) -> String {
    stack.lock().unwrap().members[SHOP].clone()
}

#[tokio::test]
async fn the_shop_registers_its_account_becomes_corporate_and_is_admitted_in_that_order() {
    let (gateway, stack) = site().await;

    gateway.prepare().await.unwrap();

    let shop = shop_of(&stack);
    let stack = stack.lock().unwrap();
    let of_the_shop: Vec<&str> = stack
        .asked
        .iter()
        .filter(|asked| asked.ends_with(&format!(" {shop}")))
        .map(String::as_str)
        .collect();
    assert_eq!(
        of_the_shop,
        [
            format!("account {shop}"),
            format!("corporate {shop}"),
            format!("admission {shop}")
        ]
    );
    assert_eq!(stack.accounts.len(), 3);
    assert_eq!(
        stack.admissions,
        BTreeMap::from([(
            shop,
            json!({
                "businessNumber": "0000000432",
                "representativeName": "Traffic Representative",
                "termsAccepted": true
            })
        )])
    );
}

#[tokio::test]
async fn a_second_start_asks_for_the_same_admission_and_changes_nothing() {
    let (gateway, stack) = site().await;
    gateway.prepare().await.unwrap();
    let first = stack.lock().unwrap().admissions.clone();
    stack.lock().unwrap().asked.clear();

    gateway.prepare().await.unwrap();

    let shop = shop_of(&stack);
    let stack = stack.lock().unwrap();
    assert_eq!(stack.admissions, first);
    assert_eq!(
        stack.asked,
        [
            "sign-up",
            "sign-up",
            "sign-up",
            &format!("admission {shop}")
        ]
    );
}

#[tokio::test]
async fn an_admission_that_is_refused_ends_the_start_with_its_answer() {
    let (gateway, stack) = site().await;
    stack.lock().unwrap().admission_answers = Some((
        StatusCode::BAD_REQUEST,
        json!({"error": "BANK_ACCOUNT_SUSPENDED"}),
    ));

    let refused = gateway.prepare().await.unwrap_err();

    assert!(
        refused.0.contains("the admission of the shop"),
        "{refused:?}"
    );
    assert!(refused.0.contains("BANK_ACCOUNT_SUSPENDED"), "{refused:?}");
    assert!(stack.lock().unwrap().admissions.is_empty());
}
