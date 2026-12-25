use super::{approve_remittance, registered, restrict_transfers, support};
use axum::{
    Json, Router,
    extract::Request,
    http::{HeaderValue, StatusCode},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
    routing::get,
};
use banking_service::NAME;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use jaypay_common::{
    metrics::Metrics,
    service_identity::{DirectPeer, Guard, Settings, TOKEN_HEADER, Verifier, guard},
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

async fn callers() -> (Verifier, HeaderValue, HeaderValue) {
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

async fn remittance_only(request: Request, next: Next) -> Response {
    if request
        .extensions()
        .get::<DirectPeer>()
        .is_some_and(|peer| peer.matches(NAME, REMITTANCE))
    {
        next.run(request).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    }
}

#[tokio::test]
async fn transfer_boundary_requires_a_verified_remittance_caller_even_for_approved_terms() {
    let banking = registered().await;
    restrict_transfers(&banking).await;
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
    let routes = banking_service::router(Arc::new(service)).route_layer(from_fn(remittance_only));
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
    let response = request(REMITTANCE)
        .header(TOKEN_HEADER, remittance)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(banking.bank.reached(&key), 1);
    assert_eq!(banking.bank.sent(&key), 1);
}
