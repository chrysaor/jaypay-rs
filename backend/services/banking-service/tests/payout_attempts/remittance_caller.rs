use super::{approve_remittance, registered, support};
use axum::{
    Json, Router,
    http::{HeaderValue, StatusCode},
    routing::{get, post},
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
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const REMITTANCE: &str = "remittance-service";
const PAYMENT: &str = "payment-service";
const PROOF: &str = "/remittance/transfer-proof";
const APPROVALS: &str = "SELECT request_id FROM approved_remittance";
const ADMISSIONS: &str = "SELECT request_id FROM admitted_remittance";

pub(super) async fn callers() -> (Verifier, HeaderValue, HeaderValue) {
    identities(NAME, REMITTANCE).await
}

async fn identities(audience: &str, caller: &str) -> (Verifier, HeaderValue, HeaderValue) {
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
    let signed = |caller| {
        let claims = json!({
            "iss":api, "aud":audience, "sub":format!("system:serviceaccount:local:{caller}"),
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
    (verifier, signed(caller), signed(PAYMENT))
}

fn proof(id: &str) -> Value {
    json!({
        "remittanceId": id,
        "requestId": format!("remittance-{id}-transfer"),
        "destinationBank": "KB bank",
        "destinationAccount": "100-1",
        "amount": 5000
    })
}

async fn proven(Json(body): Json<Value>) -> Json<Value> {
    let id = body["remittanceId"].as_str().unwrap();
    assert_eq!(body, json!({"remittanceId":id}));
    Json(proof(id))
}

#[tokio::test]
async fn transfer_boundary_requires_a_verified_remittance_caller_and_matching_proof() {
    let banking = registered().await;
    let id = support::new_request_id();
    let key = format!("remittance-{id}-transfer");
    approve_remittance(&banking, &id).await;
    let (verifier, remittance, payment) = callers().await;
    let mut proof = axum::http::HeaderMap::new();
    proof.insert(TOKEN_HEADER, payment.clone());
    assert!(verifier.verified_peer(&proof, NAME, PAYMENT).await);
    let client = replica(&banking, Router::new().route(PROOF, post(proven)), verifier).await;
    let request = |declared: &'static str| {
        client
            .try_clone()
            .unwrap()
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
    for other in [
        support::new_request_id(),
        "settlement-10".to_owned(),
        "remittance-F0000000-0000-4000-8000-000000000001-transfer".to_owned(),
        "remittance-00000000-0000-1000-8000-000000000001-transfer".to_owned(),
    ] {
        let response = request(REMITTANCE)
            .header(TOKEN_HEADER, remittance.clone())
            .body(support::transfer_body(&other, "100-1", "5000"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        unadmitted(&banking, &other).await;
    }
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

    let changed = request(REMITTANCE)
        .header(TOKEN_HEADER, remittance.clone())
        .body(support::transfer_body(&key, "100-1", "5001"))
        .send()
        .await
        .unwrap();
    assert_eq!(changed.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(banking.bank.reached(&key), 1);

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
    assert_eq!(banking.rows(ADMISSIONS).await, [key.as_str()]);
    assert_eq!(banking.inquire(&old_key).await.1["outcome"], "APPLIED");

    let lost_id = support::new_request_id();
    let lost_key = format!("remittance-{lost_id}-transfer");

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

fn startup_error(prepare: &std::ffi::OsStr, url: Option<&str>) -> String {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_banking-service"));
    cmd.env_clear()
        .env("SERVICE_IDENTITY", "declared")
        .env("SERVICE_MEMBERSHIP_URL", "http://127.0.0.1:9")
        .env("SERVICE_MONEY_URL", "http://127.0.0.1:9")
        .env("BANKING_PREPARE_PAYOUTS", prepare);
    if let Some(url) = url {
        cmd.env("SERVICE_REMITTANCE_URL", url);
    }
    let result = cmd.output().unwrap();
    assert!(!result.status.success());
    String::from_utf8([result.stdout, result.stderr].concat()).unwrap()
}

#[cfg(unix)]
#[test]
fn invalid_preparation_switch_cannot_start_an_unrestricted_writer() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let log = startup_error(OsStr::from_bytes(&[0xff]), None);
    assert!(log.contains("BANKING_PREPARE_PAYOUTS is not unicode"));
}

#[test]
fn preparation_requires_the_remittance_service_url() {
    for url in [None, Some("malformed")] {
        assert!(startup_error("true".as_ref(), url).contains("SERVICE_REMITTANCE_URL"));
    }
}

async fn replica(
    banking: &support::Banking,
    reader: Router,
    verifier: Verifier,
) -> reqwest::RequestBuilder {
    let metrics = Metrics::default();
    let service = banking_service::banking_with_remittance(
        banking.postgres.database().await,
        banking.members.start().await,
        banking.bank.clone(),
        metrics.clone(),
        support::TEST_TIMEOUT,
        Some(support::url(support::serve(reader).await)),
    )
    .unwrap()
    .with_failpoints(banking.failpoints.clone());
    let routes = banking_service::remittance_router(Arc::new(service));
    let address = support::serve(guard(routes, Guard::proven(NAME, &metrics, verifier))).await;
    reqwest::Client::new()
        .post(format!("http://{address}/banking/firmbanking/request"))
        .header("content-type", "application/json")
}

async fn verified(
    banking: &support::Banking,
    reader: Router,
    key: &str,
) -> reqwest::RequestBuilder {
    let (verifier, remittance, _) = callers().await;
    replica(banking, reader, verifier)
        .await
        .header("x-jaypay-service", REMITTANCE)
        .header(TOKEN_HEADER, remittance)
        .body(support::transfer_body(key, "100-1", "5000"))
}

async fn unadmitted(banking: &support::Banking, key: &str) {
    assert!(banking.rows(ADMISSIONS).await.is_empty());
    assert!(banking.transfer_row(key).await.is_none());
    assert_eq!(banking.bank.reached(key), 0);
}

#[tokio::test]
async fn a_proof_for_other_terms_or_another_request_cannot_approve_a_transfer() {
    let banking = registered().await;
    let id = support::new_request_id();
    let key = format!("remittance-{id}-transfer");
    for (field, changed) in [
        ("remittanceId", json!(support::new_request_id())),
        (
            "requestId",
            json!(format!("remittance-{}-transfer", support::new_request_id())),
        ),
        ("destinationBank", json!("Other")),
        ("destinationAccount", json!("100-2")),
        ("amount", json!(5001)),
        ("amount", json!("5000")),
    ] {
        let mut reply = proof(&id);
        reply[field] = changed;
        let reader = Router::new().route(PROOF, post(move || async move { Json(reply) }));
        let response = verified(&banking, reader, &key).await.send().await.unwrap();
        assert_eq!(
            response.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "{field}"
        );
        unadmitted(&banking, &key).await;
    }
    assert!(banking.rows(APPROVALS).await.is_empty());
    approve_remittance(&banking, &id).await;
    let unavailable =
        Router::new().route(PROOF, post(|| async { StatusCode::SERVICE_UNAVAILABLE }));
    let response = verified(&banking, unavailable, &key)
        .await
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    unadmitted(&banking, &key).await;
}

#[tokio::test]
async fn failed_admission_rolls_back_the_approval_and_transfer_before_two_replicas_retry() {
    let banking = registered().await;
    let key = format!("remittance-{}-transfer", support::new_request_id());
    let reader = Router::new().route(PROOF, post(proven));
    let first = verified(&banking, reader, &key).await;
    sqlx::query("ALTER TABLE admitted_remittance ADD CONSTRAINT stop_admission CHECK (false)")
        .execute(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(
        first.send().await.unwrap().status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    unadmitted(&banking, &key).await;
    assert!(banking.rows(APPROVALS).await.is_empty());
    sqlx::query("ALTER TABLE admitted_remittance DROP CONSTRAINT stop_admission")
        .execute(banking.database.pool())
        .await
        .unwrap();
    let together = Arc::new(tokio::sync::Barrier::new(2));
    let reader = Router::new().route(
        PROOF,
        post(move |body| {
            let together = together.clone();
            async move {
                together.wait().await;
                proven(body).await
            }
        }),
    );
    let first = verified(&banking, reader.clone(), &key).await;
    let second = verified(&banking, reader, &key).await;
    let (a, b) = tokio::join!(first.send(), second.send());
    for response in [a, b] {
        assert_eq!(response.unwrap().status(), StatusCode::OK);
    }
    let replay = verified(&banking, Router::new(), &key)
        .await
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(banking.rows(APPROVALS).await, [key.as_str()]);
    assert_eq!(banking.rows(ADMISSIONS).await, [key.as_str()]);
    assert_eq!(banking.bank.reached(&key), 1);
    assert_eq!(
        banking.bank.delivered(),
        [support::company_sends(&key, "KB bank", "100-1", 5000)]
    );
}

#[tokio::test]
async fn cancellation_while_reading_proof_cannot_be_overwritten() {
    let banking = registered().await;
    let key = format!("remittance-{}-transfer", support::new_request_id());
    let waiting = Arc::new(tokio::sync::Barrier::new(2));
    let gate = waiting.clone();
    let reader = Router::new().route(
        PROOF,
        post(move |body| {
            let gate = gate.clone();
            async move {
                gate.wait().await;
                gate.wait().await;
                proven(body).await
            }
        }),
    );
    let request = verified(&banking, reader, &key).await;
    let cancel = async {
        waiting.wait().await;
        let (_, answer) = banking
            .post_json(
                "/banking/firmbanking/void",
                &json!({"requestId":key}).to_string(),
            )
            .await;
        assert_eq!(answer["outcome"], "VOIDED");
        waiting.wait().await;
    };
    let (response, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(request.send(), cancel)
    })
    .await
    .unwrap();
    assert_eq!(
        response.unwrap().status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(banking.status_of(&key).await.as_deref(), Some("CANCELLED"));
    assert!(banking.rows(APPROVALS).await.is_empty());
    assert_eq!(banking.bank.reached(&key), 0);
}

#[tokio::test]
async fn a_replica_can_resume_an_admitted_transfer_after_a_crash_without_reading_proof_again() {
    use banking_service::failpoints::TRANSFER_BEFORE_BANK;
    let banking = registered().await;
    let key = format!("remittance-{}-transfer", support::new_request_id());
    let first = verified(&banking, Router::new().route(PROOF, post(proven)), &key).await;
    fail_parallel::cfg(banking.failpoints.clone(), TRANSFER_BEFORE_BANK, "panic").unwrap();
    let answer = first.send().await;
    fail_parallel::remove(banking.failpoints.clone(), TRANSFER_BEFORE_BANK);
    assert!(answer.is_err());
    assert_eq!(banking.rows(ADMISSIONS).await, [key.as_str()]);
    assert_eq!(banking.asks_of(&key).await, Some((1, true)));
    assert_eq!(banking.bank.reached(&key), 0);
    banking.leases_end().await;
    let retry = verified(&banking, Router::new(), &key).await;
    assert_eq!(retry.send().await.unwrap().status(), StatusCode::OK);
    assert_eq!(banking.status_of(&key).await.as_deref(), Some("SUCCEEDED"));
    assert_eq!(banking.bank.sent(&key), 1);
}

#[tokio::test]
async fn banking_presents_its_remittance_token_when_reading_transfer_proof() {
    use axum::Extension;
    use banking_service::{adapter::remittance::RemittanceService, application::Remittances};
    use jaypay_common::{http_client::HttpClient, service_identity::DirectPeer};
    use std::fs;

    let (verifier, banking, payment) = identities(REMITTANCE, NAME).await;
    let routes = Router::new().route(
        PROOF,
        post(|Extension(peer): Extension<DirectPeer>, body| async move {
            assert!(peer.matches(REMITTANCE, NAME));
            proven(body).await
        }),
    );
    let identity = Guard::proven(REMITTANCE, &Metrics::default(), verifier);
    let base = support::url(support::serve(guard(routes, identity)).await);
    let id = support::new_request_id();
    let files = std::env::temp_dir().join(format!("banking-{id}"));
    fs::create_dir(&files).unwrap();
    let file = files.join(base.host_str().unwrap());
    let client = HttpClient::direct(NAME, Metrics::default(), support::TEST_TIMEOUT)
        .unwrap()
        .with_tokens(&files);
    let reader = RemittanceService::new(client, base);
    let transfer = support::company_sends(
        &format!("remittance-{id}-transfer"),
        "KB bank",
        "100-1",
        5000,
    );
    assert!(reader.prove(&transfer).await.is_err());
    fs::write(&file, payment.as_bytes()).unwrap();
    assert!(reader.prove(&transfer).await.is_err());
    fs::write(&file, banking.as_bytes()).unwrap();
    let result = reader.prove(&transfer).await;
    fs::remove_file(file).unwrap();
    fs::remove_dir(files).unwrap();
    assert_eq!(result.unwrap().to_string(), id);
}
