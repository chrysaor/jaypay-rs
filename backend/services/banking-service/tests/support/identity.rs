use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::{Json, Router, http::HeaderValue, routing::get};
use banking_service::NAME;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use jaypay_common::service_identity::{Settings, Verifier};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde_json::json;

pub const REMITTANCE: &str = "remittance-service";
pub const PAYMENT: &str = "payment-service";

pub async fn callers() -> (Verifier, HeaderValue, HeaderValue) {
    identities(NAME, REMITTANCE).await
}

pub const GATEWAY_SUBJECT: &str =
    "system:serviceaccount:envoy-gateway-system:envoy-local-gateway-1";

pub fn subject(service: &str) -> String {
    format!("system:serviceaccount:local:{service}")
}

pub async fn identities(audience: &str, caller: &str) -> (Verifier, HeaderValue, HeaderValue) {
    let (verifier, [caller, payment]) =
        proven(audience, [&subject(caller), &subject(PAYMENT)]).await;
    (verifier, caller, payment)
}

pub async fn proven<const N: usize>(
    audience: &str,
    subjects: [&str; N],
) -> (Verifier, [HeaderValue; N]) {
    let rng = SystemRandom::new();
    let algorithm = &ECDSA_P256_SHA256_FIXED_SIGNING;
    let document = EcdsaKeyPair::generate_pkcs8(algorithm, &rng).unwrap();
    let pair = EcdsaKeyPair::from_pkcs8(algorithm, document.as_ref(), &rng).unwrap();
    let point = pair.public_key().as_ref();
    let keys = json!({"keys": [{
        "kty":"EC", "crv":"P-256", "alg":"ES256", "use":"sig",
        "x": BASE64.encode(&point[1..33]), "y": BASE64.encode(&point[33..])
    }]});
    let listener = super::listener().await;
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
    let signed = |subject: &str| {
        let claims = json!({
            "iss":api, "aud":audience, "sub":subject,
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
    (verifier, subjects.map(signed))
}
