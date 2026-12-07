mod support;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{http_client::HttpClient, metrics::Metrics};
use membership_service::adapter::vault::{KeyNotRead, read_key_within};
use serde_json::json;
use support::{TEST_TIMEOUT, Vault, generated, serve, url};

#[derive(Clone)]
struct LateVault {
    key: String,
    refusals: Vec<StatusCode>,
    asked: Arc<AtomicUsize>,
}

impl LateVault {
    fn refusing(refusals: Vec<StatusCode>) -> Self {
        Self {
            key: generated(32),
            refusals,
            asked: Arc::default(),
        }
    }

    async fn start(&self) -> jaypay_common::http_client::Url {
        url(serve(
            Router::new()
                .route("/v1/kv-v1/data/encrypt/data/dbkey", get(late))
                .with_state(self.clone()),
        )
        .await)
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

async fn late(State(vault): State<LateVault>) -> Response {
    let asked = vault.asked.fetch_add(1, Ordering::SeqCst);
    match vault.refusals.get(asked) {
        Some(status) => (*status, Json(json!({ "errors": [] }))).into_response(),
        None => Json(json!({ "data": { "data": { "key": vault.key } } })).into_response(),
    }
}

fn client() -> HttpClient {
    HttpClient::new("test-caller", Metrics::default(), TEST_TIMEOUT).unwrap()
}

#[tokio::test]
async fn a_key_that_vault_holds_at_once_is_read_without_a_wait() {
    let vault = Vault::holding(generated(24));
    let settings = vault.settings(vault.start().await);
    let started = Instant::now();

    let key = read_key_within(&client(), &settings, Duration::from_secs(10)).await;

    assert_eq!(key, Ok(vault.key));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
async fn a_key_that_vault_holds_a_moment_later_is_read_after_the_wait() {
    let vault = LateVault::refusing(vec![StatusCode::SERVICE_UNAVAILABLE, StatusCode::NOT_FOUND]);
    let settings = Vault::holding(vault.key.clone()).settings(vault.start().await);

    let key = read_key_within(&client(), &settings, Duration::from_secs(10)).await;

    assert_eq!(key, Ok(vault.key.clone()));
    assert_eq!(vault.asked(), 3);
}

#[tokio::test]
async fn a_key_that_vault_never_holds_stops_the_start_when_the_wait_is_over() {
    let vault = LateVault::refusing(vec![StatusCode::NOT_FOUND; 100]);
    let settings = Vault::holding(vault.key.clone()).settings(vault.start().await);
    let started = Instant::now();

    let key = read_key_within(&client(), &settings, Duration::from_secs(2)).await;

    assert_eq!(key, Err(KeyNotRead::Missing));
    assert!(started.elapsed() >= Duration::from_secs(2));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(vault.asked() >= 2);
}
