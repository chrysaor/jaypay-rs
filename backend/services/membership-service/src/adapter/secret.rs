use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    body::Bytes,
    http::{HeaderValue, Request, StatusCode, header::AUTHORIZATION},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use http_body_util::{BodyExt, Empty, Limited};
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::{client::legacy::Client, rt::TokioExecutor};
use jaypay_common::service_identity::IDENTITY_DIRECTORY;
use rustls::pki_types::{CertificateDer, pem::PemObject};
use serde::Deserialize;
use tokio::{
    fs,
    time::{sleep, timeout},
};
use uuid::Uuid;

use super::vault::Aes;

const FAILED: &str = "membership key verification failed";
const MAX_RESPONSE: usize = 64 * 1024;
const ATTEMPT: Duration = Duration::from_secs(5);
const DEADLINE: Duration = Duration::from_secs(12);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Secret {
    api_version: String,
    kind: String,
    metadata: Metadata,
    immutable: bool,
    r#type: String,
    data: Data,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    namespace: String,
    name: String,
    uid: String,
    deletion_timestamp: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    key: String,
}

pub(crate) async fn verified(
    environment: &str,
    name: &str,
    uid: &str,
    fixture: &str,
) -> Result<Aes, &'static str> {
    read(
        environment,
        name,
        uid,
        fixture,
        Path::new(IDENTITY_DIRECTORY),
        "https://kubernetes.default.svc",
    )
    .await
}

async fn read(
    environment: &str,
    name: &str,
    uid: &str,
    fixture: &str,
    identity: &Path,
    api: &str,
) -> Result<Aes, &'static str> {
    if !matches!(environment, "dev" | "prod")
        || !name.starts_with("membership-key-")
        || name.ends_with('-')
        || name.len() > 63
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        || !Uuid::parse_str(uid).is_ok_and(|id| !id.is_nil() && id.to_string() == uid)
        || fixture.is_empty()
    {
        return Err(FAILED);
    }
    let namespace = format!("{environment}-membership-keys");
    let url = format!("{api}/api/v1/namespaces/{namespace}/secrets/{name}");
    let body = timeout(DEADLINE, fetch(identity, environment, &url))
        .await
        .map_err(|_| FAILED)??;
    let secret: Secret = serde_json::from_slice(&body).map_err(|_| FAILED)?;
    if secret.api_version != "v1"
        || secret.kind != "Secret"
        || secret.r#type != "Opaque"
        || !secret.immutable
        || secret.metadata.namespace != namespace
        || secret.metadata.name != name
        || secret.metadata.uid != uid
        || secret.metadata.deletion_timestamp.is_some()
    {
        return Err(FAILED);
    }
    let bytes = STANDARD.decode(secret.data.key).map_err(|_| FAILED)?;
    Aes::verified(
        std::str::from_utf8(&bytes).map_err(|_| FAILED)?,
        environment,
        fixture,
    )
}

async fn fetch(identity: &Path, environment: &str, url: &str) -> Result<Bytes, &'static str> {
    let namespace = fs::read_to_string(identity.join("namespace"))
        .await
        .map_err(|_| FAILED)?;
    if namespace.trim() != environment {
        return Err(FAILED);
    }
    let pem = fs::read(identity.join("ca.crt"))
        .await
        .map_err(|_| FAILED)?;
    let mut roots = rustls::RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(&pem) {
        roots
            .add(certificate.map_err(|_| FAILED)?)
            .map_err(|_| FAILED)?;
    }
    if roots.is_empty() {
        return Err(FAILED);
    }
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| FAILED)?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let connector = HttpsConnectorBuilder::new()
        .with_tls_config(tls)
        .https_only()
        .enable_http1()
        .build();
    let client = Client::builder(TokioExecutor::new()).build(connector);
    for attempt in 0..3 {
        if attempt > 0 {
            sleep(Duration::from_secs(1)).await;
        }
        let token = fs::read_to_string(identity.join("token"))
            .await
            .map_err(|_| FAILED)?;
        let token = token.trim();
        if token.is_empty() || token.bytes().any(|b| b.is_ascii_whitespace()) {
            return Err(FAILED);
        }
        let mut header = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| FAILED)?;
        header.set_sensitive(true);
        let request = Request::get(url)
            .header(AUTHORIZATION, header)
            .body(Empty::<Bytes>::new())
            .map_err(|_| FAILED)?;
        let exchange = async {
            let response = client.request(request).await.map_err(|_| FAILED)?;
            match response.status() {
                StatusCode::OK => {
                    let body = Limited::new(response.into_body(), MAX_RESPONSE)
                        .collect()
                        .await
                        .map_err(|_| FAILED)?;
                    Ok(Some(body.to_bytes()))
                }
                StatusCode::TOO_MANY_REQUESTS
                | StatusCode::BAD_GATEWAY
                | StatusCode::SERVICE_UNAVAILABLE
                | StatusCode::GATEWAY_TIMEOUT => Ok(None),
                _ => Err(FAILED),
            }
        };
        if let Ok(result) = timeout(ATTEMPT, exchange).await
            && let Some(body) = result?
        {
            return Ok(body);
        }
    }
    Err(FAILED)
}

#[cfg(test)]
mod tests;
