use super::{approve_remittance, registered, support};
use axum::{
    Json, Router,
    http::{HeaderValue, StatusCode},
    routing::get,
};
use banking_service::NAME;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use jaypay_common::{
    metrics::Metrics,
    service_identity::{Guard, Settings, TOKEN_HEADER, Verifier, guard},
};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const REMITTANCE: &str = "remittance-service";
const PAYMENT: &str = "payment-service";

pub(super) async fn callers() -> (Verifier, HeaderValue, HeaderValue) {
    let rng = SystemRandom::new();
    let algorithm = &ECDSA_P256_SHA256_FIXED_SIGNING;
    let document = EcdsaKeyPair::generate_pkcs8(algorithm, &rng).unwrap();
    let pair = EcdsaKeyPair::from_pkcs8(algorithm, document.as_ref(), &rng).unwrap();
    let point = pair.public_key().as_ref();
    let keys = json!({"keys": [{
        "kty":"EC", "crv":"P-256", "alg":"ES256", "use":"sig",
        "x": BASE64.encode(&point[1..33]), "y": BASE64.encode(&point[33..])
    }]});
    let listener = support::listener().await;
    let api = format!("http://{}", listener.local_addr().unwrap());
    let discovery = json!({"issuer":api});
    let router = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(|| async move { Json(discovery) }),
        )
        .route("/openid/v1/jwks", get(|| async move { Json(keys) }));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let verifier = Verifier::new(Settings {
        audience: NAME.into(),
        namespace: "local".into(),
        gateway: "system:serviceaccount:envoy-gateway-system:envoy-local-gateway-".into(),
        api: api.parse().unwrap(),
        api_token: None,
        ca: None,
        keys_kept: Duration::from_secs(300),
        refetch_gap: Duration::ZERO,
    })
    .unwrap();
    let signed = |caller| {
        let claims = json!({
            "iss":api, "aud":NAME, "sub":format!("system:serviceaccount:local:{caller}"),
            "exp": SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()+300
        });
        let message = format!(
            "{}.{}",
            BASE64.encode(json!({"alg":"ES256"}).to_string()),
            BASE64.encode(claims.to_string())
        );
        let signature = pair.sign(&rng, message.as_bytes()).unwrap();
        let mut value =
            HeaderValue::from_str(&format!("{message}.{}", BASE64.encode(signature.as_ref())))
                .unwrap();
        value.set_sensitive(true);
        value
    };
    (verifier, signed(REMITTANCE), signed(PAYMENT))
}

#[tokio::test]
async fn transfer_boundary_requires_a_verified_remittance_caller_even_for_approved_terms() {
    let banking = registered().await;
    let id = support::new_request_id();
    let key = format!("remittance-{id}-transfer");
    approve_remittance(&banking, &id).await;
    let (verifier, remittance, payment) = callers().await;
    let mut proof = axum::http::HeaderMap::new();
    proof.insert(TOKEN_HEADER, payment.clone());
    assert!(verifier.verified_peer(&proof, NAME, PAYMENT).await);
    let metrics = Metrics::default();
    let service = banking_service::banking(
        banking.database.clone(),
        banking.members.start().await,
        banking.bank.clone(),
        metrics.clone(),
        support::TEST_TIMEOUT,
    )
    .unwrap();
    let routes = banking_service::remittance_router(Arc::new(service));
    let address = support::serve(guard(routes, Guard::proven(NAME, &metrics, verifier))).await;
    let client = reqwest::Client::new();
    let request = |declared: &'static str| {
        client
            .post(format!("http://{address}/banking/firmbanking/request"))
            .header("content-type", "application/json")
            .header("x-jaypay-service", declared)
            .body(support::transfer_body(&key, "100-1", "5000"))
    };
    assert_eq!(
        request(REMITTANCE).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    for declared in [REMITTANCE, PAYMENT] {
        let response = request(declared)
            .header(TOKEN_HEADER, payment.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    assert!(banking.transfer_row(&key).await.is_none());
    assert_eq!(banking.bank.reached(&key), 0);
    for (account, amount) in [("100-2", "5000"), ("100-1", "5001")] {
        let response = request(REMITTANCE)
            .header(TOKEN_HEADER, remittance.clone())
            .body(support::transfer_body(&key, account, amount))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(banking.transfer_row(&key).await.is_none());
        assert_eq!(banking.bank.reached(&key), 0);
    }
    let response = request(REMITTANCE)
        .header(TOKEN_HEADER, remittance.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(banking.bank.reached(&key), 1);
    assert_eq!(banking.bank.sent(&key), 1);

    let old_id = support::new_request_id();
    let old_key = format!("remittance-{old_id}-transfer");
    banking.bank.lose_answers("100-1");
    assert_eq!(
        banking.transfer(&old_key, "100-1", "5000").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    approve_remittance(&banking, &old_id).await;
    let old = request(REMITTANCE)
        .header(TOKEN_HEADER, remittance.clone())
        .body(support::transfer_body(&old_key, "100-1", "5000"))
        .send()
        .await
        .unwrap();
    assert_eq!(old.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(banking.bank.reached(&old_key), 1);
    assert_eq!(banking.inquire(&old_key).await.1["outcome"], "APPLIED");

    let lost_id = support::new_request_id();
    let lost_key = format!("remittance-{lost_id}-transfer");
    approve_remittance(&banking, &lost_id).await;
    let retry = || {
        request(REMITTANCE)
            .header(TOKEN_HEADER, remittance.clone())
            .body(support::transfer_body(&lost_key, "100-1", "5000"))
    };
    assert_eq!(
        retry().send().await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    sqlx::query("UPDATE approved_remittance SET amount = amount + 1 WHERE request_id = $1")
        .bind(&lost_key)
        .execute(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(
        retry().send().await.unwrap().status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(banking.asks_of(&lost_key).await, Some((1, true)));
    assert_eq!(banking.inquire(&lost_key).await.1["outcome"], "APPLIED");
    assert_eq!(banking.bank.reached(&lost_key), 1);
    assert_eq!(banking.bank.sent(&lost_key), 1);
}

#[cfg(unix)]
#[test]
fn invalid_preparation_switch_cannot_start_an_unrestricted_writer() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, process::Command};
    let result = Command::new(env!("CARGO_BIN_EXE_banking-service"))
        .env_clear()
        .env("SERVICE_IDENTITY", "declared")
        .env("SERVICE_MEMBERSHIP_URL", "http://127.0.0.1:9")
        .env("SERVICE_MONEY_URL", "http://127.0.0.1:9")
        .env("BANKING_PREPARE_PAYOUTS", OsStr::from_bytes(&[0xff]))
        .output()
        .unwrap();
    assert!(!result.status.success());
    let log = [result.stdout, result.stderr].concat();
    assert!(String::from_utf8_lossy(&log).contains("BANKING_PREPARE_PAYOUTS is not unicode"));
}
