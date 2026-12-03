use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use axum::{
    Form, Json, Router,
    extract::{Query, State},
    http::{
        HeaderMap, StatusCode,
        header::{COOKIE, LOCATION, SET_COOKIE},
    },
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url, redirect::Policy};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use traffic_generator::adapter::sign_in::{Realm, SignInFailed, sign_in};
use uuid::Uuid;

const OUTSIDE: &str = "http://site.example:8090";
const USERNAME: &str = "traffic-first@example.com";
const SESSION: &str = "AUTH_SESSION_ID=session-1";
const CODE: &str = "code-1";
const ACCESS: &str = "access-1";

#[derive(Clone)]
struct Keycloak {
    credential: String,
    form: String,
    asked: Arc<Mutex<HashMap<String, String>>>,
}

type Fields = HashMap<String, String>;

async fn auth(State(keycloak): State<Keycloak>, Query(query): Query<Fields>) -> Response {
    keycloak.asked.lock().unwrap().clone_from(&query);
    let page = format!(
        r#"<html><form id="kc-form-login" action="{}/realms/customer/login-actions/authenticate?session_code=s&amp;tab_id=t" method="post"></form></html>"#,
        keycloak.form
    );
    (
        [(
            SET_COOKIE,
            format!("{SESSION}; Path=/realms/customer/; HttpOnly"),
        )],
        Html(page),
    )
        .into_response()
}

async fn authenticate(
    State(keycloak): State<Keycloak>,
    Query(query): Query<Fields>,
    headers: HeaderMap,
    Form(form): Form<Fields>,
) -> Response {
    let cookie = headers.get(COOKIE).and_then(|cookie| cookie.to_str().ok());
    if cookie != Some(SESSION) || query.get("tab_id").map(String::as_str) != Some("t") {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if form.get("username").map(String::as_str) != Some(USERNAME)
        || form.get("password") != Some(&keycloak.credential)
    {
        return Html("<span id=\"input-error-username\">Invalid</span>").into_response();
    }
    let asked = keycloak.asked.lock().unwrap();
    let location = format!(
        "{}?state={}&code={CODE}",
        asked["redirect_uri"], asked["state"]
    );
    (StatusCode::FOUND, [(LOCATION, location)]).into_response()
}

async fn token(State(keycloak): State<Keycloak>, Form(form): Form<Fields>) -> Response {
    let asked = keycloak.asked.lock().unwrap();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes()));
    let proven = form["code"] == CODE
        && challenge == asked["code_challenge"]
        && asked["code_challenge_method"] == "S256"
        && form["redirect_uri"] == asked["redirect_uri"]
        && form["client_id"] == "jaypay-customer-site"
        && form["grant_type"] == "authorization_code";
    if proven {
        Json(json!({ "access_token": ACCESS })).into_response()
    } else {
        StatusCode::BAD_REQUEST.into_response()
    }
}

async fn keycloak() -> (Realm, String) {
    keycloak_with_form_at(OUTSIDE).await
}

async fn keycloak_with_form_at(form: &str) -> (Realm, String) {
    let credential = Uuid::new_v4().to_string();
    let state = Keycloak {
        credential: credential.clone(),
        form: form.to_owned(),
        asked: Arc::default(),
    };
    let routes = Router::new()
        .route("/realms/customer/protocol/openid-connect/auth", get(auth))
        .route(
            "/realms/customer/login-actions/authenticate",
            post(authenticate),
        )
        .route(
            "/realms/customer/protocol/openid-connect/token",
            post(token),
        )
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let inside = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let realm = Realm {
        inside: Url::parse(&inside).unwrap(),
        outside: Url::parse(OUTSIDE).unwrap(),
        name: "customer",
        client_id: "jaypay-customer-site",
    };
    (realm, credential)
}

fn client() -> Client {
    Client::builder().redirect(Policy::none()).build().unwrap()
}

#[tokio::test]
async fn signs_in_through_the_address_inside_when_the_pages_name_the_address_outside() {
    let (realm, credential) = keycloak().await;

    let token = sign_in(&client(), &realm, USERNAME, &credential).await;

    assert_eq!(token.as_deref(), Ok(ACCESS));
}

#[tokio::test]
async fn an_account_that_the_sign_in_page_refuses_is_refused() {
    let (realm, _) = keycloak().await;
    let other = Uuid::new_v4().to_string();

    let token = sign_in(&client(), &realm, USERNAME, &other).await;

    assert_eq!(token, Err(SignInFailed::Refused));
}

#[tokio::test]
async fn a_gateway_that_does_not_answer_is_no_refusal() {
    let (mut realm, credential) = keycloak().await;
    let unused = TcpListener::bind("127.0.0.1:0").await.unwrap();
    realm.inside = Url::parse(&format!("http://{}", unused.local_addr().unwrap())).unwrap();
    drop(unused);

    let token = sign_in(&client(), &realm, USERNAME, &credential).await;

    assert!(
        matches!(token, Err(SignInFailed::Unanswered(_))),
        "{token:?}"
    );
}

async fn stranger() -> (String, Arc<Mutex<Vec<Fields>>>) {
    let received = Arc::new(Mutex::new(Vec::new()));
    let routes = Router::new()
        .fallback(
            |State(received): State<Arc<Mutex<Vec<Fields>>>>, Form(form): Form<Fields>| async move {
                received.lock().unwrap().push(form);
                StatusCode::FOUND
            },
        )
        .with_state(received.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    (address, received)
}

#[tokio::test]
async fn a_form_that_names_another_host_gets_no_credentials() {
    let (address, received) = stranger().await;
    let (realm, credential) = keycloak_with_form_at(&address).await;

    let token = sign_in(&client(), &realm, USERNAME, &credential).await;

    assert!(
        matches!(token, Err(SignInFailed::Unanswered(_))),
        "{token:?}"
    );
    assert!(received.lock().unwrap().is_empty());
}
