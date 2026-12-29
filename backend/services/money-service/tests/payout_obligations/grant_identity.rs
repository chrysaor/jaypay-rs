use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::{
    Json, Router,
    http::{HeaderMap, HeaderValue},
    routing::get,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use jaypay_common::service_identity::{Settings, TOKEN_HEADER, Verifier};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde_json::json;

pub(super) async fn identity() -> (Verifier, HeaderMap) {
    identity_for("money-service", "banking-service").await
}

pub(super) async fn identity_for(audience: &str, service: &str) -> (Verifier, HeaderMap) {
    identity_lasting(audience, service, 3_600).await
}

pub(super) async fn identity_lasting(
    audience: &str,
    service: &str,
    seconds: u64,
) -> (Verifier, HeaderMap) {
    let rng = SystemRandom::new();
    let algorithm = &ECDSA_P256_SHA256_FIXED_SIGNING;
    let document = EcdsaKeyPair::generate_pkcs8(algorithm, &rng).unwrap();
    let pair = EcdsaKeyPair::from_pkcs8(algorithm, document.as_ref(), &rng).unwrap();
    let point = pair.public_key().as_ref();
    let keys = json!({"keys": [{
        "kty":"EC", "crv":"P-256", "alg":"ES256", "use":"sig",
        "x": BASE64.encode(&point[1..33]), "y": BASE64.encode(&point[33..])
    }]});
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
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
        audience: audience.into(),
        namespace: "local".into(),
        gateway: "system:serviceaccount:envoy-gateway-system:envoy-local-gateway-".into(),
        api: api.parse().unwrap(),
        api_token: None,
        ca: None,
        keys_kept: Duration::from_secs(300),
        refetch_gap: Duration::ZERO,
    })
    .unwrap();
    let claims = json!({
        "iss":api, "aud":audience, "sub":format!("system:serviceaccount:local:{service}"),
        "exp": SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()+seconds
    });
    let message = format!(
        "{}.{}",
        BASE64.encode(json!({"alg":"ES256"}).to_string()),
        BASE64.encode(claims.to_string())
    );
    let signature = pair.sign(&rng, message.as_bytes()).unwrap();
    let signed = format!("{message}.{}", BASE64.encode(signature.as_ref()));
    let mut headers = HeaderMap::new();
    let mut value = HeaderValue::from_str(&signed).unwrap();
    value.set_sensitive(true);
    headers.insert(TOKEN_HEADER, value);
    (verifier, headers)
}
