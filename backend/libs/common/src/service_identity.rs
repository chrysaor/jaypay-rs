use std::{
    collections::HashMap,
    error::Error,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Router,
    body::Bytes,
    extract::{MatchedPath, Request, State},
    http::{self, HeaderMap, HeaderValue, StatusCode, header::AUTHORIZATION},
    middleware::{Next, from_fn_with_state},
    response::Response,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use http_body_util::{BodyExt, Empty};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use reqwest::Url;
use ring::signature::{self, RsaPublicKeyComponents, UnparsedPublicKey};
use rustls::pki_types::{CertificateDer, pem::PemObject};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::sync::Mutex;
use tracing::warn;

use crate::{
    customer::{MEMBER_HEADER, SITE_HEADER},
    error::Refusal,
    metrics::Metrics,
    staff::{SERVICE_HEADER, SIGNED_IN_HEADER, STAFF_HEADER},
};

pub const TOKEN_HEADER: &str = "x-jaypay-service-token";
pub const PROOF_HEADER: &str = "x-jaypay-service-proof";
pub const GATEWAY: &str = "gateway";
pub const MODE_VARIABLE: &str = "SERVICE_IDENTITY";
pub const TOKEN_DIRECTORY: &str = "/var/run/jaypay/service-tokens";
pub const IDENTITY_DIRECTORY: &str = "/var/run/jaypay/identity";
const CLUSTER_API: &str = "https://kubernetes.default.svc";
const SERVICE_ACCOUNT: &str = "system:serviceaccount:";
const STAFF_HEADERS: [&str; 4] = [
    STAFF_HEADER,
    "x-jaypay-staff-roles",
    "x-jaypay-staff-groups",
    SIGNED_IN_HEADER,
];
const SITE_HEADERS: [&str; 2] = [SITE_HEADER, MEMBER_HEADER];
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
const KEYS_KEPT: Duration = Duration::from_secs(300);
const REFETCH_GAP: Duration = Duration::from_secs(10);
const PROVEN: &str = "PROVEN";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceProof {
    Proven,
    Declared,
}

impl ServiceProof {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Proven => PROVEN,
            Self::Declared => "DECLARED",
        }
    }
}

pub fn proof(headers: &HeaderMap) -> ServiceProof {
    if headers
        .get(PROOF_HEADER)
        .is_some_and(|value| value.as_bytes() == PROVEN.as_bytes())
    {
        ServiceProof::Proven
    } else {
        ServiceProof::Declared
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Proven,
    Declared,
}

impl Mode {
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
        match value.map(str::trim) {
            Some("proven") => Ok(Self::Proven),
            Some("declared") => Ok(Self::Declared),
            Some(other) => Err(format!(
                "{MODE_VARIABLE} is '{other}', set it to proven or declared"
            )),
            None => Err(format!("set {MODE_VARIABLE} to proven or declared")),
        }
    }

    pub fn from_env() -> Result<Self, String> {
        Self::parse(std::env::var(MODE_VARIABLE).ok().as_deref())
    }
}

pub type Callers = HashMap<String, HashMap<String, Vec<String>>>;

static CALLERS: LazyLock<Callers> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../callers.json"))
        .expect("callers.json maps each service to its routes and their callers")
});

pub fn callers() -> &'static Callers {
    &CALLERS
}

pub fn may_call(callee: &str, route: &str, caller: &str) -> bool {
    CALLERS
        .get(callee)
        .and_then(|routes| routes.get(route))
        .is_some_and(|allowed| allowed.iter().any(|name| name == caller))
}

pub struct Settings {
    pub audience: String,
    pub namespace: String,
    pub gateway: String,
    pub api: Url,
    pub api_token: Option<PathBuf>,
    pub ca: Option<PathBuf>,
    pub keys_kept: Duration,
    pub refetch_gap: Duration,
}

impl Settings {
    pub fn in_cluster(audience: &str) -> Result<Self, String> {
        let directory = Path::new(IDENTITY_DIRECTORY);
        let read = |name: &str| {
            let path = directory.join(name);
            fs::read_to_string(&path)
                .map_err(|failure| format!("{} is not readable: {failure}", path.display()))
                .map(|text| text.trim().to_owned())
                .and_then(|text| {
                    if text.is_empty() {
                        Err(format!("{} is empty", path.display()))
                    } else {
                        Ok(text)
                    }
                })
        };
        Ok(Self {
            audience: audience.to_owned(),
            namespace: read("namespace")?,
            gateway: read("gateway")?,
            api: Url::parse(CLUSTER_API).map_err(|failure| failure.to_string())?,
            api_token: Some(directory.join("token")),
            ca: Some(directory.join("ca.crt")),
            keys_kept: KEYS_KEPT,
            refetch_gap: REFETCH_GAP,
        })
    }
}

type Https = Client<HttpsConnector<HttpConnector>, Empty<Bytes>>;

#[derive(Clone)]
enum Key {
    Rsa { modulus: Vec<u8>, exponent: Vec<u8> },
    Ec(Vec<u8>),
}

struct Keys {
    issuer: String,
    keys: HashMap<String, Key>,
    fetched: Instant,
}

#[derive(Clone)]
pub struct Verifier {
    settings: Arc<Settings>,
    client: Https,
    keys: Arc<Mutex<Option<Keys>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refused {
    Missing,
    Invalid,
    KeysNotRead,
    NotACaller,
    Mismatch,
    NotAllowed,
    StaffNotFromGateway,
    SiteNotFromGateway,
}

impl Refused {
    fn refusal(self) -> (StatusCode, Refusal) {
        let (status, error, message) = match self {
            Self::Missing => (
                StatusCode::UNAUTHORIZED,
                "SERVICE_TOKEN_MISSING",
                "Send the token of the calling service in X-JayPay-Service-Token.",
            ),
            Self::Invalid => (
                StatusCode::UNAUTHORIZED,
                "SERVICE_TOKEN_INVALID",
                "The token of the calling service is not signed by the cluster for this service, or it expired.",
            ),
            Self::KeysNotRead => (
                StatusCode::SERVICE_UNAVAILABLE,
                "SERVICE_KEYS_NOT_READ",
                "This service could not read the signing keys of the cluster.",
            ),
            Self::NotACaller | Self::NotAllowed => (
                StatusCode::FORBIDDEN,
                "CALLER_NOT_ALLOWED",
                "The calling service may not call this route.",
            ),
            Self::Mismatch => (
                StatusCode::FORBIDDEN,
                "SERVICE_NAME_MISMATCH",
                "X-JayPay-Service names another service than the token of the caller.",
            ),
            Self::StaffNotFromGateway => (
                StatusCode::FORBIDDEN,
                "STAFF_HEADER_NOT_FROM_GATEWAY",
                "Only the gateway names a staff member, their roles and their groups.",
            ),
            Self::SiteNotFromGateway => (
                StatusCode::FORBIDDEN,
                "SITE_HEADER_NOT_FROM_GATEWAY",
                "Only the gateway marks a request of the customer site and names its member.",
            ),
        };
        (status, Refusal { error, message })
    }
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    fn names(&self, audience: &str) -> bool {
        match self {
            Self::One(one) => one == audience,
            Self::Many(many) => many.iter().any(|one| one == audience),
        }
    }
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: Audience,
    exp: i64,
    nbf: Option<i64>,
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
}

#[derive(Deserialize)]
struct Jwk {
    kty: String,
    kid: Option<String>,
    n: Option<String>,
    e: Option<String>,
    crv: Option<String>,
    x: Option<String>,
    y: Option<String>,
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

fn decoded(part: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(part).ok()
}

fn read_json<T: DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_str(text).ok()
}

fn part<T: DeserializeOwned>(encoded: &str) -> Option<T> {
    read_json(&String::from_utf8(decoded(encoded)?).ok()?)
}

fn key_of(jwk: &Jwk) -> Option<Key> {
    match jwk.kty.as_str() {
        "RSA" => Some(Key::Rsa {
            modulus: decoded(jwk.n.as_deref()?)?,
            exponent: decoded(jwk.e.as_deref()?)?,
        }),
        "EC" if jwk.crv.as_deref() == Some("P-256") => {
            let mut point = vec![4];
            point.extend(decoded(jwk.x.as_deref()?)?);
            point.extend(decoded(jwk.y.as_deref()?)?);
            Some(Key::Ec(point))
        }
        _ => None,
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs() as i64)
        .unwrap_or_default()
}

impl Verifier {
    pub fn new(settings: Settings) -> Result<Self, String> {
        let mut roots = rustls::RootCertStore::empty();
        if let Some(ca) = &settings.ca {
            let pem = fs::read(ca)
                .map_err(|failure| format!("{} is not readable: {failure}", ca.display()))?;
            for certificate in CertificateDer::pem_slice_iter(&pem) {
                let certificate = certificate.map_err(|failure| {
                    format!("{} holds no certificate: {failure}", ca.display())
                })?;
                roots
                    .add(certificate)
                    .map_err(|failure| format!("{}: {failure}", ca.display()))?;
            }
        }
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|failure| failure.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let connector = HttpsConnectorBuilder::new()
            .with_tls_config(tls)
            .https_or_http()
            .enable_http1()
            .build();
        Ok(Self {
            settings: Arc::new(settings),
            client: Client::builder(TokioExecutor::new()).build(connector),
            keys: Arc::default(),
        })
    }

    async fn get(&self, path: &str) -> Result<String, String> {
        let url = self
            .settings
            .api
            .join(path)
            .map_err(|failure| failure.to_string())?;
        let mut request = http::Request::get(url.as_str());
        if let Some(file) = &self.settings.api_token {
            let credential = tokio::fs::read_to_string(file)
                .await
                .map_err(|failure| format!("{} is not readable: {failure}", file.display()))?;
            request = request.header(AUTHORIZATION, format!("Bearer {}", credential.trim()));
        }
        let request = request
            .body(Empty::new())
            .map_err(|failure| failure.to_string())?;
        let exchange = async {
            let response = self
                .client
                .request(request)
                .await
                .map_err(|failure| failure.to_string())?;
            let status = response.status();
            let body = response
                .into_body()
                .collect()
                .await
                .map_err(|failure| failure.to_string())?
                .to_bytes();
            if !status.is_success() {
                return Err(format!("{url} answered {status}"));
            }
            String::from_utf8(body.to_vec()).map_err(|failure| failure.to_string())
        };
        tokio::time::timeout(FETCH_TIMEOUT, exchange)
            .await
            .map_err(|_| format!("{url} did not answer in {FETCH_TIMEOUT:?}"))?
    }

    async fn fetch(&self) -> Result<Keys, String> {
        let discovery: Discovery = read_json(&self.get("/.well-known/openid-configuration").await?)
            .ok_or("the discovery document of the cluster names no issuer")?;
        let jwks: Jwks = read_json(&self.get("/openid/v1/jwks").await?)
            .ok_or("the cluster answered no key set")?;
        let keys = jwks
            .keys
            .iter()
            .filter_map(|jwk| Some((jwk.kid.clone().unwrap_or_default(), key_of(jwk)?)))
            .collect();
        Ok(Keys {
            issuer: discovery.issuer,
            keys,
            fetched: Instant::now(),
        })
    }

    async fn key(&self, kid: &str) -> Result<(String, Key), Refused> {
        let mut kept = self.keys.lock().await;
        let mut fetched_now = false;
        if kept
            .as_ref()
            .is_none_or(|keys| keys.fetched.elapsed() >= self.settings.keys_kept)
        {
            match self.fetch().await {
                Ok(keys) => {
                    *kept = Some(keys);
                    fetched_now = true;
                }
                Err(failure) => {
                    warn!(error = %failure, "the signing keys of the cluster were not read");
                    if kept.is_none() {
                        return Err(Refused::KeysNotRead);
                    }
                }
            }
        }
        let found = |keys: &Keys| {
            keys.keys
                .get(kid)
                .map(|key| (keys.issuer.clone(), key.clone()))
        };
        let keys = kept.as_ref().ok_or(Refused::KeysNotRead)?;
        if let Some(found) = found(keys) {
            return Ok(found);
        }
        if fetched_now || keys.fetched.elapsed() < self.settings.refetch_gap {
            return Err(Refused::Invalid);
        }
        match self.fetch().await {
            Ok(keys) => {
                let answer = found(&keys).ok_or(Refused::Invalid);
                *kept = Some(keys);
                answer
            }
            Err(failure) => {
                warn!(error = %failure, "the signing keys of the cluster were not read again");
                Err(Refused::Invalid)
            }
        }
    }

    async fn verify(&self, token: &str) -> Result<String, Refused> {
        let mut parts = token.split('.');
        let (Some(header), Some(payload), Some(signed), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Refused::Invalid);
        };
        let header: Header = part(header).ok_or(Refused::Invalid)?;
        let signature = decoded(signed).ok_or(Refused::Invalid)?;
        let message = &token[..token.len() - signed.len() - 1];
        let (issuer, key) = self.key(header.kid.as_deref().unwrap_or_default()).await?;
        let verified = match (header.alg.as_str(), key) {
            ("RS256", Key::Rsa { modulus, exponent }) => RsaPublicKeyComponents {
                n: modulus,
                e: exponent,
            }
            .verify(
                &signature::RSA_PKCS1_2048_8192_SHA256,
                message.as_bytes(),
                &signature,
            )
            .is_ok(),
            ("ES256", Key::Ec(point)) => {
                UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, point)
                    .verify(message.as_bytes(), &signature)
                    .is_ok()
            }
            _ => false,
        };
        if !verified {
            return Err(Refused::Invalid);
        }
        let claims: Claims = part(payload).ok_or(Refused::Invalid)?;
        let now = now();
        if claims.iss != issuer
            || !claims.aud.names(&self.settings.audience)
            || claims.exp <= now
            || claims.nbf.is_some_and(|nbf| nbf > now)
        {
            return Err(Refused::Invalid);
        }
        self.caller(&claims.sub).ok_or(Refused::NotACaller)
    }

    pub async fn verified_peer(&self, headers: &HeaderMap, audience: &str, expected: &str) -> bool {
        if self.settings.audience != audience
            || expected == GATEWAY
            || STAFF_HEADERS
                .iter()
                .chain(&SITE_HEADERS)
                .any(|name| headers.contains_key(*name))
            || !single_identity(headers)
            || headers
                .get(SERVICE_HEADER)
                .is_some_and(|value| value.to_str().map(str::trim).ok() != Some(expected))
        {
            return false;
        }
        let Some(token) = headers
            .get(TOKEN_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
        else {
            return false;
        };
        !token.is_empty()
            && self
                .verify(token)
                .await
                .is_ok_and(|caller| caller == expected)
    }

    fn caller(&self, subject: &str) -> Option<String> {
        if let Some(suffix) = subject.strip_prefix(self.settings.gateway.as_str())
            && !suffix.is_empty()
            && suffix.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return Some(GATEWAY.to_owned());
        }
        let (namespace, name) = subject.strip_prefix(SERVICE_ACCOUNT)?.split_once(':')?;
        (namespace == self.settings.namespace && !name.is_empty() && name != GATEWAY)
            .then(|| name.to_owned())
    }
}

fn single_identity(headers: &HeaderMap) -> bool {
    headers.get_all(TOKEN_HEADER).iter().count() == 1
        && headers.get_all(SERVICE_HEADER).iter().count() <= 1
}

#[derive(Clone)]
pub struct DirectPeer {
    audience: &'static str,
    caller: String,
}

impl DirectPeer {
    pub fn matches(&self, audience: &str, expected: &str) -> bool {
        self.audience == audience && self.caller == expected
    }
}

#[derive(Clone)]
pub struct Guard {
    service: &'static str,
    verifier: Option<Verifier>,
    metrics: Metrics,
}

impl Guard {
    pub fn declared(service: &'static str, metrics: &Metrics) -> Self {
        Self {
            service,
            verifier: None,
            metrics: metrics.clone(),
        }
    }

    pub fn proven(service: &'static str, metrics: &Metrics, verifier: Verifier) -> Self {
        Self {
            service,
            verifier: Some(verifier),
            metrics: metrics.clone(),
        }
    }

    pub fn from_env(service: &'static str, metrics: &Metrics) -> Result<Self, Box<dyn Error>> {
        Ok(match Mode::from_env()? {
            Mode::Declared => Self::declared(service, metrics),
            Mode::Proven => Self::proven(
                service,
                metrics,
                Verifier::new(Settings::in_cluster(service)?)?,
            ),
        })
    }

    async fn caller(
        &self,
        verifier: &Verifier,
        headers: &HeaderMap,
        route: Option<String>,
    ) -> Result<String, Refused> {
        let token = headers
            .get(TOKEN_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .ok_or(Refused::Missing)?;
        let caller = verifier.verify(token).await?;
        if let Some(declared) = headers.get(SERVICE_HEADER)
            && declared.to_str().map(str::trim).ok() != Some(caller.as_str())
        {
            return Err(Refused::Mismatch);
        }
        if caller == GATEWAY {
            return Ok(caller);
        }
        if STAFF_HEADERS.iter().any(|name| headers.contains_key(*name)) {
            return Err(Refused::StaffNotFromGateway);
        }
        if SITE_HEADERS.iter().any(|name| headers.contains_key(*name)) {
            return Err(Refused::SiteNotFromGateway);
        }
        if let Some(route) = route
            && !may_call(self.service, &route, &caller)
        {
            return Err(Refused::NotAllowed);
        }
        Ok(caller)
    }
}

pub fn guard(router: Router, guard: Guard) -> Router {
    router.layer(from_fn_with_state(guard, admit))
}

async fn admit(State(guard): State<Guard>, mut request: Request, next: Next) -> Response {
    request.extensions_mut().remove::<DirectPeer>();
    request.headers_mut().remove(PROOF_HEADER);
    let Some(verifier) = &guard.verifier else {
        request.headers_mut().remove(TOKEN_HEADER);
        return next.run(request).await;
    };
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|route| format!("{} {}", request.method(), route.as_str()));
    let incoming = request.headers().clone();
    match guard.caller(verifier, &incoming, route).await {
        Ok(caller) => {
            let headers = request.headers_mut();
            headers.remove(TOKEN_HEADER);
            if caller != GATEWAY
                && let Ok(name) = HeaderValue::from_str(&caller)
            {
                headers.insert(SERVICE_HEADER, name);
            }
            headers.insert(PROOF_HEADER, HeaderValue::from_static(PROVEN));
            if caller != GATEWAY
                && verifier.settings.audience == guard.service
                && single_identity(&incoming)
            {
                request.extensions_mut().insert(DirectPeer {
                    audience: guard.service,
                    caller,
                });
            }
            next.run(request).await
        }
        Err(refused) => {
            let (status, refusal) = refused.refusal();
            guard.metrics.refused_caller(refusal.error);
            warn!(
                service = guard.service,
                reason = refusal.error,
                path = request.uri().path(),
                "a caller was refused"
            );
            refusal.answer(status)
        }
    }
}
