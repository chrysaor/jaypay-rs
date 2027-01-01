use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jaypay_common::{
    http_client::{HttpClient, Method, Url},
    metrics::Metrics,
    service_identity::{
        self, GATEWAY, Guard, PROOF_HEADER, Settings, TOKEN_HEADER, Verifier, proof,
    },
    staff::{SERVICE_HEADER, SIGNED_IN_HEADER, STAFF_HEADER},
};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde_json::{Value, json};
use tokio::net::TcpListener;

const CALLEE: &str = "banking-service";
const NAMESPACE: &str = "local";
const GATEWAY_ACCOUNTS: &str = "system:serviceaccount:envoy-gateway-system:envoy-local-gateway-";

fn random_text(bytes: usize) -> String {
    let mut drawn = vec![0; bytes];
    SystemRandom::new().fill(&mut drawn).unwrap();
    URL_SAFE_NO_PAD.encode(drawn)
}

struct Signer {
    kid: String,
    pair: EcdsaKeyPair,
}

impl Signer {
    fn generated() -> Self {
        Self::generated_as(&random_text(8))
    }

    fn generated_as(kid: &str) -> Self {
        let random = SystemRandom::new();
        let document =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random).unwrap();
        let pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, document.as_ref(), &random)
                .unwrap();
        Self {
            kid: kid.to_owned(),
            pair,
        }
    }

    fn jwk(&self) -> Value {
        let point = self.pair.public_key().as_ref();
        json!({
            "kty": "EC",
            "crv": "P-256",
            "use": "sig",
            "alg": "ES256",
            "kid": self.kid,
            "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
        })
    }

    fn signed(&self, claims: &Value) -> String {
        let header = json!({"alg": "ES256", "kid": self.kid, "typ": "JWT"});
        let message = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature = self
            .pair
            .sign(&SystemRandom::new(), message.as_bytes())
            .unwrap();
        format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn claims(issuer: &str, subject: &str, audience: &str, expires_in: i64) -> Value {
    json!({
        "iss": issuer,
        "sub": subject,
        "aud": [audience],
        "iat": now() - 10,
        "nbf": now() - 10,
        "exp": now() + expires_in,
        "kubernetes.io": {"namespace": NAMESPACE},
    })
}

fn account(name: &str) -> String {
    format!("system:serviceaccount:{NAMESPACE}:{name}")
}

fn gateway_account() -> String {
    format!("{GATEWAY_ACCOUNTS}{}", "0a1b2c3d")
}

#[derive(Clone)]
struct Issuer {
    name: String,
    keys: Arc<Mutex<Vec<Value>>>,
    fetched: Arc<AtomicUsize>,
    credential: Arc<String>,
    up: Arc<Mutex<bool>>,
}

async fn discovery(State(issuer): State<Issuer>, headers: HeaderMap) -> Response {
    if !issuer.admits(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(json!({
        "issuer": issuer.name,
        "jwks_uri": format!("{}/openid/v1/jwks", issuer.name),
    }))
    .into_response()
}

async fn jwks(State(issuer): State<Issuer>, headers: HeaderMap) -> Response {
    if !issuer.admits(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    issuer.fetched.fetch_add(1, Ordering::SeqCst);
    let keys = issuer.keys.lock().unwrap().clone();
    Json(json!({ "keys": keys })).into_response()
}

impl Issuer {
    fn admits(&self, headers: &HeaderMap) -> bool {
        *self.up.lock().unwrap()
            && headers
                .get(AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                == Some(format!("Bearer {}", self.credential).as_str())
    }

    fn serve_keys(&self, signers: &[&Signer]) {
        *self.keys.lock().unwrap() = signers.iter().map(|signer| signer.jwk()).collect();
    }
}

struct Cluster {
    issuer: Issuer,
    api: Url,
    files: PathBuf,
}

async fn cluster(signers: &[&Signer]) -> Cluster {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let files = std::env::temp_dir().join(format!("service-identity-{}", random_text(9)));
    std::fs::create_dir_all(files.join("tokens")).unwrap();
    let issuer = Issuer {
        name: format!(
            "https://issuer-{}.cluster.test",
            random_text(6).to_lowercase()
        ),
        keys: Arc::default(),
        fetched: Arc::default(),
        credential: Arc::new(random_text(24)),
        up: Arc::new(Mutex::new(true)),
    };
    std::fs::write(files.join("api-token"), issuer.credential.as_str()).unwrap();
    issuer.serve_keys(signers);
    let routes = Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/openid/v1/jwks", get(jwks))
        .with_state(issuer.clone());
    tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    Cluster {
        issuer,
        api: Url::parse(&format!("http://{address}")).unwrap(),
        files,
    }
}

impl Cluster {
    fn settings(&self) -> Settings {
        Settings {
            audience: CALLEE.to_owned(),
            namespace: NAMESPACE.to_owned(),
            gateway: GATEWAY_ACCOUNTS.to_owned(),
            api: self.api.clone(),
            api_token: Some(self.files.join("api-token")),
            ca: None,
            keys_kept: Duration::from_secs(300),
            refetch_gap: Duration::ZERO,
        }
    }

    fn token(&self, signer: &Signer, subject: &str, audience: &str, expires_in: i64) -> String {
        signer.signed(&claims(&self.issuer.name, subject, audience, expires_in))
    }
}

async fn seen(headers: HeaderMap) -> Json<Value> {
    let text = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    Json(json!({
        "service": text(SERVICE_HEADER),
        "staff": text(STAFF_HEADER),
        "proof": proof(&headers).as_str(),
        "token": text(TOKEN_HEADER),
    }))
}

fn callee_routes() -> Router {
    Router::new()
        .route("/banking/info", post(seen))
        .route("/banking/statement-reconciliation/balance", get(seen))
        .route(
            "/banking/statement-reconciliation/statements/{day}",
            get(seen),
        )
        .route("/banking/statement-reconciliation/issues", get(seen))
        .route(
            "/banking/statement-reconciliation/statements/{day}/in-force",
            get(seen),
        )
        .route(
            "/banking/statement-reconciliation/statements/{day}/in-force/lines",
            get(seen),
        )
        .route("/banking/account/{membershipId}", get(seen))
}

async fn serve(router: Router) -> Url {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Url::parse(&format!("http://{address}")).unwrap()
}

async fn proven_callee(cluster: &Cluster, metrics: &Metrics) -> Url {
    let verifier = Verifier::new(cluster.settings()).unwrap();
    serve(service_identity::guard(
        callee_routes(),
        Guard::proven(CALLEE, metrics, verifier),
    ))
    .await
}

struct Answer {
    status: StatusCode,
    body: Value,
}

async fn send(url: &Url, method: Method, path: &str, headers: &[(&str, &str)]) -> Answer {
    let mut request = reqwest::Client::new().request(method, url.join(path).unwrap());
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.send().await.unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    Answer {
        status,
        body: serde_json::from_str(&text).unwrap_or(Value::Null),
    }
}

#[tokio::test]
async fn a_token_of_the_cluster_proves_the_name_of_the_calling_service() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let token = cluster.token(&signer, &account("remittance-service"), CALLEE, 600);

    let answer = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[
            (TOKEN_HEADER, &token),
            (SERVICE_HEADER, "remittance-service"),
        ],
    )
    .await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        answer.body,
        json!({"service": "remittance-service", "staff": null, "proof": "PROVEN", "token": null})
    );
}

#[tokio::test]
async fn a_request_without_a_token_is_refused_by_name_and_counted() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let metrics = Metrics::default();
    let callee = proven_callee(&cluster, &metrics).await;

    let answer = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(SERVICE_HEADER, "remittance-service")],
    )
    .await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body["error"], "SERVICE_TOKEN_MISSING");
    assert!(
        metrics
            .encode()
            .contains(r#"service_identity_refusals_total{reason="SERVICE_TOKEN_MISSING"} 1"#),
        "{}",
        metrics.encode()
    );
}

#[tokio::test]
async fn a_token_signed_by_a_key_the_cluster_does_not_publish_is_refused() {
    let published = Signer::generated();
    let forged = Signer::generated_as(&published.kid);
    let cluster = cluster(&[&published]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let token = cluster.token(&forged, &account("remittance-service"), CALLEE, 600);

    let answer = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &token)],
    )
    .await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body["error"], "SERVICE_TOKEN_INVALID");
}

#[tokio::test]
async fn a_token_for_another_audience_is_refused() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let token = cluster.token(
        &signer,
        &account("remittance-service"),
        "membership-service",
        600,
    );

    let answer = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &token)],
    )
    .await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body["error"], "SERVICE_TOKEN_INVALID");
}

#[tokio::test]
async fn an_expired_token_is_refused() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let token = cluster.token(&signer, &account("remittance-service"), CALLEE, -5);

    let answer = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &token)],
    )
    .await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body["error"], "SERVICE_TOKEN_INVALID");
}

#[tokio::test]
async fn a_token_of_another_issuer_is_refused() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let token = signer.signed(&claims(
        "https://another-cluster.test",
        &account("remittance-service"),
        CALLEE,
        600,
    ));

    let answer = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &token)],
    )
    .await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body["error"], "SERVICE_TOKEN_INVALID");
}

#[tokio::test]
async fn a_service_that_names_another_service_than_its_token_is_refused() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let token = cluster.token(&signer, &account("remittance-service"), CALLEE, 600);

    let answer = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &token), (SERVICE_HEADER, "wallet-service")],
    )
    .await;

    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.body["error"], "SERVICE_NAME_MISMATCH");
}

#[tokio::test]
async fn a_service_may_call_only_the_routes_listed_for_it() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let token = cluster.token(&signer, &account("payment-service"), CALLEE, 600);

    let refused = send(
        &callee,
        Method::GET,
        "/banking/statement-reconciliation/balance",
        &[(TOKEN_HEADER, &token)],
    )
    .await;
    let admitted = send(
        &callee,
        Method::GET,
        "/banking/account/7",
        &[(TOKEN_HEADER, &token)],
    )
    .await;

    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(refused.body["error"], "CALLER_NOT_ALLOWED");
    assert_eq!(admitted.status, StatusCode::OK);
    assert_eq!(admitted.body["service"], "payment-service");
}

#[tokio::test]
async fn only_money_service_reads_the_balance_and_the_issues_of_the_bank_and_not_the_revisions() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let money = cluster.token(&signer, &account("money-service"), CALLEE, 600);
    let payment = cluster.token(&signer, &account("payment-service"), CALLEE, 600);
    let revisions = "/banking/statement-reconciliation/statements/2026-12-21";

    let refused = async |path: &str, caller: &str| {
        let answer = send(&callee, Method::GET, path, &[(TOKEN_HEADER, caller)]).await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(answer.body["error"], "CALLER_NOT_ALLOWED", "{path}");
    };
    refused(revisions, &money).await;
    for path in [
        "/banking/statement-reconciliation/balance?after=2026-12-20",
        "/banking/statement-reconciliation/issues?from=2026-12-20&to=2026-12-21",
        "/banking/statement-reconciliation/statements/2026-12-21/in-force",
        "/banking/statement-reconciliation/statements/2026-12-21/in-force/lines?document=a",
    ] {
        refused(path, &payment).await;
        let admitted = send(&callee, Method::GET, path, &[(TOKEN_HEADER, &money)]).await;
        assert_eq!(admitted.status, StatusCode::OK, "{path}");
        assert_eq!(admitted.body["service"], "money-service");
        assert_eq!(admitted.body["proof"], "PROVEN");
        let unproven = send(
            &callee,
            Method::GET,
            path,
            &[(SERVICE_HEADER, "money-service")],
        )
        .await;
        assert_eq!(unproven.status, StatusCode::UNAUTHORIZED, "{path}");
    }
}

#[tokio::test]
async fn a_service_account_of_another_namespace_is_no_caller() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let token = cluster.token(
        &signer,
        "system:serviceaccount:dev:remittance-service",
        CALLEE,
        600,
    );

    let answer = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &token)],
    )
    .await;

    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.body["error"], "CALLER_NOT_ALLOWED");
}

#[tokio::test]
async fn only_the_gateway_may_name_a_staff_member() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let service = cluster.token(&signer, &account("remittance-service"), CALLEE, 600);
    let gateway = cluster.token(&signer, &gateway_account(), CALLEE, 600);

    let from_a_service = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &service), (STAFF_HEADER, "operator-kim")],
    )
    .await;
    let from_the_gateway = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &gateway), (STAFF_HEADER, "operator-kim")],
    )
    .await;

    assert_eq!(from_a_service.status, StatusCode::FORBIDDEN);
    assert_eq!(
        from_a_service.body["error"],
        "STAFF_HEADER_NOT_FROM_GATEWAY"
    );
    assert_eq!(from_the_gateway.status, StatusCode::OK);
    assert_eq!(
        from_the_gateway.body,
        json!({"service": null, "staff": "operator-kim", "proof": "PROVEN", "token": null})
    );
}

#[tokio::test]
async fn only_the_gateway_may_tell_when_a_staff_member_signed_in() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let service = cluster.token(&signer, &account("remittance-service"), CALLEE, 600);
    let gateway = cluster.token(&signer, &gateway_account(), CALLEE, 600);

    let from_a_service = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &service), (SIGNED_IN_HEADER, "1798813390")],
    )
    .await;
    let from_the_gateway = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &gateway), (SIGNED_IN_HEADER, "1798813390")],
    )
    .await;

    assert_eq!(from_a_service.status, StatusCode::FORBIDDEN);
    assert_eq!(
        from_a_service.body["error"],
        "STAFF_HEADER_NOT_FROM_GATEWAY"
    );
    assert_eq!(from_the_gateway.status, StatusCode::OK);
}

#[tokio::test]
async fn the_gateway_may_call_every_route_and_name_itself() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let gateway = cluster.token(&signer, &gateway_account(), CALLEE, 600);
    let lookalike = cluster.token(
        &signer,
        "system:serviceaccount:envoy-gateway-system:envoy-local-gatewayx",
        CALLEE,
        600,
    );

    let named = send(
        &callee,
        Method::GET,
        "/banking/account/7",
        &[(TOKEN_HEADER, &gateway), (SERVICE_HEADER, GATEWAY)],
    )
    .await;
    let lookalike = send(
        &callee,
        Method::GET,
        "/banking/account/7",
        &[(TOKEN_HEADER, &lookalike)],
    )
    .await;

    assert_eq!(named.status, StatusCode::OK);
    assert_eq!(named.body["service"], GATEWAY);
    assert_eq!(lookalike.status, StatusCode::FORBIDDEN);
    assert_eq!(lookalike.body["error"], "CALLER_NOT_ALLOWED");
}

#[tokio::test]
async fn the_sender_reads_its_token_file_again_for_every_request() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let host = callee.host_str().unwrap().to_owned();
    let client = HttpClient::new(
        "remittance-service",
        Metrics::default(),
        Duration::from_secs(2),
    )
    .unwrap()
    .with_tokens(cluster.files.join("tokens"));
    let written = cluster.files.join("tokens").join(&host);
    std::fs::write(
        &written,
        cluster.token(&signer, &account("remittance-service"), CALLEE, -5),
    )
    .unwrap();

    let stale = client
        .exchange(Method::POST, &callee, "/banking/info", &[], |request| {
            request
        })
        .await
        .unwrap();
    std::fs::write(
        &written,
        format!(
            "{}\n",
            cluster.token(&signer, &account("remittance-service"), CALLEE, 600)
        ),
    )
    .unwrap();
    let renewed = client
        .exchange(Method::POST, &callee, "/banking/info", &[], |request| {
            request
        })
        .await
        .unwrap();

    assert_eq!(stale.status, StatusCode::UNAUTHORIZED);
    assert_eq!(renewed.status, StatusCode::OK);
}

#[tokio::test]
async fn the_sender_sends_no_token_where_it_has_none() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, Router::new().route("/banking/info", post(seen)))
            .await
            .unwrap()
    });
    let empty = std::env::temp_dir().join(format!("service-identity-{}", random_text(9)));
    let client = HttpClient::new(
        "remittance-service",
        Metrics::default(),
        Duration::from_secs(2),
    )
    .unwrap()
    .with_tokens(empty);
    let base = Url::parse(&format!("http://{address}")).unwrap();

    let reply = client
        .exchange(Method::POST, &base, "/banking/info", &[], |request| request)
        .await
        .unwrap();

    let body: Value = serde_json::from_str(std::str::from_utf8(&reply.body).unwrap()).unwrap();
    assert_eq!(body["token"], Value::Null);
    assert_eq!(body["service"], "remittance-service");
}

#[tokio::test]
async fn a_new_key_of_the_cluster_is_fetched_when_a_token_names_it_and_a_dropped_key_stops_working()
{
    let old = Signer::generated();
    let new = Signer::generated();
    let cluster = cluster(&[&old]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let by_old = cluster.token(&old, &account("remittance-service"), CALLEE, 600);
    let by_new = cluster.token(&new, &account("remittance-service"), CALLEE, 600);

    let before = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &by_old)],
    )
    .await;
    cluster.issuer.serve_keys(&[&new]);
    let rotated = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &by_new)],
    )
    .await;
    let dropped = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &by_old)],
    )
    .await;

    assert_eq!(before.status, StatusCode::OK);
    assert_eq!(rotated.status, StatusCode::OK);
    assert_eq!(dropped.status, StatusCode::UNAUTHORIZED);
    assert_eq!(cluster.issuer.fetched.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn keys_are_kept_between_requests() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let token = cluster.token(&signer, &account("remittance-service"), CALLEE, 600);

    for _ in 0..3 {
        let answer = send(
            &callee,
            Method::POST,
            "/banking/info",
            &[(TOKEN_HEADER, &token)],
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK);
    }

    assert_eq!(cluster.issuer.fetched.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn keys_the_cluster_does_not_hand_out_answer_service_unavailable() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    *cluster.issuer.up.lock().unwrap() = false;
    let callee = proven_callee(&cluster, &Metrics::default()).await;
    let token = cluster.token(&signer, &account("remittance-service"), CALLEE, 600);

    let answer = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[(TOKEN_HEADER, &token)],
    )
    .await;

    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.body["error"], "SERVICE_KEYS_NOT_READ");
}

#[tokio::test]
async fn a_declared_name_is_taken_as_declared_and_a_forged_proof_is_dropped() {
    let callee = serve(service_identity::guard(
        callee_routes(),
        Guard::declared(CALLEE, &Metrics::default()),
    ))
    .await;

    let answer = send(
        &callee,
        Method::POST,
        "/banking/info",
        &[
            (SERVICE_HEADER, "payment-service"),
            (PROOF_HEADER, "PROVEN"),
        ],
    )
    .await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body["service"], "payment-service");
    assert_eq!(answer.body["proof"], "DECLARED");
}

#[test]
fn the_mode_is_one_of_two_named_values() {
    assert_eq!(
        service_identity::Mode::parse(Some("proven")),
        Ok(service_identity::Mode::Proven)
    );
    assert_eq!(
        service_identity::Mode::parse(Some("declared")),
        Ok(service_identity::Mode::Declared)
    );
    assert!(service_identity::Mode::parse(None).is_err());
    assert!(service_identity::Mode::parse(Some("trusted")).is_err());
}

#[test]
fn every_listed_caller_is_a_service_that_calls_and_no_route_lists_the_gateway() {
    let callers = service_identity::callers();
    let services = [
        "banking-service",
        "membership-service",
        "money-service",
        "money-aggregation-service",
        "money-query-service",
        "payment-service",
        "remittance-service",
        "wallet-service",
    ];

    assert!(!callers.is_empty());
    for (callee, routes) in callers {
        assert!(services.contains(&callee.as_str()), "{callee}");
        for (route, allowed) in routes {
            let (method, path) = route.split_once(' ').unwrap();
            assert!(
                ["GET", "POST", "PUT", "DELETE"].contains(&method),
                "{route}"
            );
            assert!(path.starts_with('/'), "{route}");
            assert!(!allowed.is_empty(), "{route}");
            for caller in allowed {
                assert!(services.contains(&caller.as_str()), "{caller}");
                assert_ne!(caller, callee);
            }
        }
    }
}

#[test]
fn membership_service_is_a_caller_of_no_route() {
    for (callee, routes) in service_identity::callers() {
        for (route, allowed) in routes {
            assert!(
                !allowed.iter().any(|caller| caller == "membership-service"),
                "{callee} {route}"
            );
        }
    }
}

#[tokio::test]
async fn a_direct_peer_requires_its_own_valid_token_for_the_receiver() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let audience = "money-service";
    let expected = "banking-service";
    let verifier = Verifier::new(Settings {
        audience: audience.to_owned(),
        ..cluster.settings()
    })
    .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(SERVICE_HEADER, expected.parse().unwrap());
    headers.insert(PROOF_HEADER, "PROVEN".parse().unwrap());
    assert!(!verifier.verified_peer(&headers, audience, expected).await);

    let peer = account(expected);
    for (subject, target, lifetime) in [
        (account("payment-service"), audience, 60),
        (gateway_account(), audience, 60),
        (peer.clone(), "wallet-service", 60),
        (peer.clone(), audience, -10),
    ] {
        let credential = cluster.token(&signer, &subject, target, lifetime);
        headers.insert(TOKEN_HEADER, credential.parse().unwrap());
        assert!(!verifier.verified_peer(&headers, audience, expected).await);
    }

    headers.clear();
    let gateway = cluster.token(&signer, &gateway_account(), audience, 60);
    headers.insert(TOKEN_HEADER, gateway.parse().unwrap());
    assert!(!verifier.verified_peer(&headers, audience, GATEWAY).await);

    let credential = cluster.token(&signer, &peer, audience, 60);
    headers.insert(TOKEN_HEADER, credential.parse().unwrap());
    assert!(verifier.verified_peer(&headers, audience, expected).await);
    assert!(
        !verifier
            .verified_peer(&headers, "wallet-service", expected)
            .await
    );
    assert!(
        !verifier
            .verified_peer(&headers, audience, "payment-service")
            .await
    );
    headers.insert(SERVICE_HEADER, "payment-service".parse().unwrap());
    assert!(!verifier.verified_peer(&headers, audience, expected).await);
    headers.insert(SERVICE_HEADER, expected.parse().unwrap());
    assert!(verifier.verified_peer(&headers, audience, expected).await);
    for name in [
        TOKEN_HEADER,
        SERVICE_HEADER,
        STAFF_HEADER,
        "x-jaypay-customer-site",
    ] {
        let mut ambiguous = headers.clone();
        ambiguous.append(name, expected.parse().unwrap());
        assert!(!verifier.verified_peer(&ambiguous, audience, expected).await);
    }
}

async fn direct(request: axum::extract::Request) -> Json<Value> {
    let peer = request.extensions().get::<service_identity::DirectPeer>();
    Json(json!({
        "present": peer.is_some(),
        "expected": peer.is_some_and(|peer| peer.matches(CALLEE, "remittance-service")),
        "other": peer.is_some_and(|peer| peer.matches("wallet-service", "remittance-service")),
        "token": request.headers().contains_key(TOKEN_HEADER),
    }))
}

#[tokio::test]
async fn only_an_unambiguous_direct_caller_reaches_the_handler_as_that_peer() {
    let signer = Signer::generated();
    let cluster = cluster(&[&signer]).await;
    let metrics = Metrics::default();
    let route = "/banking/info";
    let routes = Router::new().route(route, post(direct));
    let proven = Guard::proven(CALLEE, &metrics, Verifier::new(cluster.settings()).unwrap());
    let url = serve(service_identity::guard(routes.clone(), proven.clone())).await;
    let caller = "remittance-service";
    let credential = cluster.token(&signer, &account(caller), CALLEE, 60);
    let valid = [
        (TOKEN_HEADER, credential.as_str()),
        (SERVICE_HEADER, caller),
    ];
    let yes = json!({"present": true, "expected": true, "other": false, "token": false});
    let no = json!({"present": false, "expected": false, "other": false, "token": false});
    for headers in [&valid[..1], &valid[..]] {
        assert_eq!(send(&url, Method::POST, route, headers).await.body, yes);
    }
    let wallet = cluster.token(&signer, &account("wallet-service"), CALLEE, 60);
    let another = send(&url, Method::POST, route, &[(TOKEN_HEADER, &wallet)]).await;
    assert_eq!(another.body["present"], true);
    assert_eq!(another.body["expected"], false);

    let gateway = cluster.token(&signer, &gateway_account(), CALLEE, 60);
    for headers in [
        vec![(TOKEN_HEADER, gateway.as_str()), (PROOF_HEADER, "PROVEN")],
        vec![valid[0], valid[0]],
        vec![valid[0], valid[1], valid[1]],
    ] {
        assert_eq!(send(&url, Method::POST, route, &headers).await.body, no);
    }
    let wrong = cluster.token(&signer, &account(caller), "wallet-service", 60);
    let expired = cluster.token(&signer, &account(caller), CALLEE, -60);
    for headers in [
        vec![(TOKEN_HEADER, gateway.as_str()), valid[1]],
        vec![(TOKEN_HEADER, wallet.as_str()), valid[1]],
        vec![(TOKEN_HEADER, wrong.as_str())],
        vec![(TOKEN_HEADER, expired.as_str())],
        vec![valid[0], (STAFF_HEADER, caller)],
        vec![valid[0], ("x-jaypay-customer-site", caller)],
        vec![valid[1], (PROOF_HEADER, "PROVEN")],
    ] {
        assert!(
            send(&url, Method::POST, route, &headers)
                .await
                .status
                .is_client_error()
        );
    }

    let declared = service_identity::guard(routes.clone(), Guard::declared(CALLEE, &metrics));
    let nested = service_identity::guard(declared.clone(), proven);
    let other_verifier = Verifier::new(Settings {
        audience: "wallet-service".to_owned(),
        ..cluster.settings()
    })
    .unwrap();
    let mismatched =
        service_identity::guard(routes, Guard::proven(CALLEE, &metrics, other_verifier));
    for router in [declared, nested] {
        assert_eq!(
            send(&serve(router).await, Method::POST, route, &valid)
                .await
                .body,
            no
        );
    }
    assert_eq!(
        send(
            &serve(mismatched).await,
            Method::POST,
            route,
            &[(TOKEN_HEADER, &wrong)]
        )
        .await
        .body,
        no
    );
}
