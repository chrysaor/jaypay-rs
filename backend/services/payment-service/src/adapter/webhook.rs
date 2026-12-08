use std::{net::SocketAddr, sync::Arc};

use http_body_util::Full;
use hyper::{
    Request,
    body::Bytes,
    client::conn::http1::handshake,
    header::{CONTENT_TYPE, HOST, USER_AGENT},
};
use hyper_util::rt::TokioIo;
use reqwest::Url;
use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use tokio::{
    net::{TcpStream, lookup_host},
    time::timeout,
};
use tokio_rustls::TlsConnector;

use crate::{
    application::{OutgoingWebhook, SendOutcome, WebhookSender},
    domain::webhook::{WebhookUrl, is_public},
};

pub const SIGNATURE_HEADER: &str = "JayPay-Signature";
pub const EVENT_ID_HEADER: &str = "JayPay-Event-Id";
pub const EVENT_TYPE_HEADER: &str = "JayPay-Event-Type";
const AGENT: &str = "JayPay-Webhooks/1";

pub fn webhook_url(text: &str) -> WebhookUrl {
    let text = text.trim().to_owned();
    match Url::parse(&text) {
        Ok(url) => WebhookUrl {
            scheme: url.scheme().to_owned(),
            host: url.host_str().unwrap_or_default().to_owned(),
            has_credentials: !url.username().is_empty() || url.password().is_some(),
            text: url.to_string(),
        },
        Err(_) => WebhookUrl {
            text,
            scheme: String::new(),
            host: String::new(),
            has_credentials: false,
        },
    }
}

pub struct HttpWebhookSender {
    private_addresses_allowed: bool,
    tls: TlsConnector,
}

enum Exchange {
    Unreachable,
    Handshake,
    Request,
}

impl Exchange {
    fn text(&self) -> &'static str {
        match self {
            Self::Unreachable => "The endpoint could not be reached",
            Self::Handshake => "The TLS handshake with the endpoint failed",
            Self::Request => "The request to the endpoint failed",
        }
    }
}

impl HttpWebhookSender {
    pub fn new(private_addresses_allowed: bool) -> Self {
        let mut roots = RootCertStore::empty();
        for certificate in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(certificate);
        }
        let config =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .expect("the aws-lc-rs provider supports the default TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
        Self {
            private_addresses_allowed,
            tls: TlsConnector::from(Arc::new(config)),
        }
    }

    async fn addresses(&self, url: &Url) -> Result<Vec<SocketAddr>, String> {
        let host = bare_host(url).ok_or("The endpoint URL names no host")?;
        let port = url
            .port_or_known_default()
            .ok_or("The endpoint URL names no port")?;
        let addresses: Vec<SocketAddr> = lookup_host((host, port))
            .await
            .map_err(|_| "The host of the endpoint did not resolve".to_owned())?
            .collect();
        if addresses.is_empty() {
            return Err("The host of the endpoint resolved to no address".to_owned());
        }
        if !self.private_addresses_allowed
            && addresses.iter().any(|address| !is_public(address.ip()))
        {
            return Err(
                "The host of the endpoint resolves to an address that is not public, so nothing was sent"
                    .to_owned(),
            );
        }
        Ok(addresses)
    }

    async fn post(&self, webhook: &OutgoingWebhook<'_>) -> Result<u16, String> {
        let url = Url::parse(webhook.url).map_err(|_| "The endpoint URL is not readable")?;
        let https = url.scheme() == "https";
        if !https && !(self.private_addresses_allowed && url.scheme() == "http") {
            return Err("The endpoint URL is not https, so nothing was sent".to_owned());
        }
        timeout(webhook.timeout, async {
            let addresses = self.addresses(&url).await?;
            let stream = TcpStream::connect(&addresses[..])
                .await
                .map_err(|_| Exchange::Unreachable.text().to_owned())?;
            if https {
                let name = ServerName::try_from(bare_host(&url).unwrap_or_default().to_owned())
                    .map_err(|_| "The host of the endpoint is not a TLS server name".to_owned())?;
                let stream = self
                    .tls
                    .connect(name, stream)
                    .await
                    .map_err(|_| Exchange::Handshake.text().to_owned())?;
                exchange(TokioIo::new(stream), &url, webhook).await
            } else {
                exchange(TokioIo::new(stream), &url, webhook).await
            }
        })
        .await
        .map_err(|_| {
            format!(
                "The endpoint did not answer within {} seconds",
                webhook.timeout.as_secs_f64()
            )
        })?
    }
}

fn bare_host(url: &Url) -> Option<&str> {
    url.host_str()
        .map(|host| host.trim_start_matches('[').trim_end_matches(']'))
}

async fn exchange<I>(io: I, url: &Url, webhook: &OutgoingWebhook<'_>) -> Result<u16, String>
where
    I: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    let failed = |_| Exchange::Request.text().to_owned();
    let (mut sender, connection) = handshake(io).await.map_err(failed)?;
    let host = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_owned(),
    };
    let target = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    };
    let request = Request::post(target)
        .header(HOST, host)
        .header(CONTENT_TYPE, "application/json")
        .header(USER_AGENT, AGENT)
        .header(SIGNATURE_HEADER, webhook.signature)
        .header(EVENT_ID_HEADER, webhook.event_id)
        .header(EVENT_TYPE_HEADER, webhook.event_type)
        .body(Full::new(Bytes::from(webhook.body.to_owned())))
        .map_err(|_| Exchange::Request.text().to_owned())?;
    let mut connection = std::pin::pin!(connection);
    tokio::select! {
        answered = sender.send_request(request) => {
            answered.map(|response| response.status().as_u16()).map_err(failed)
        }
        _ = &mut connection => Err(Exchange::Request.text().to_owned()),
    }
}

impl WebhookSender for HttpWebhookSender {
    async fn send(&self, webhook: &OutgoingWebhook<'_>) -> SendOutcome {
        match self.post(webhook).await {
            Ok(status_code) => SendOutcome {
                status_code: Some(status_code),
                error: None,
            },
            Err(error) => SendOutcome {
                status_code: None,
                error: Some(error),
            },
        }
    }
}
