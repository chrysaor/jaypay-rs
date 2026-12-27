use std::{convert::Infallible, fs, net::SocketAddr, path::Path, sync::Arc, time::Duration};

use http_body_util::{Empty, Full};
use hyper::{
    Method, Request, Response, StatusCode,
    body::Bytes,
    client,
    header::{AUTHORIZATION, CONTENT_TYPE},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, pem::PemObject},
};
use serde_json::json;
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::{sleep, timeout},
};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use super::{ISSUER, LIFETIME, Result, credentials::PublicKey, now, publish, read_plan, receiver};

const DISCOVERY: &str = "/.well-known/openid-configuration";
const JWKS: &str = "/openid/v1/jwks";
const LIMIT: Duration = Duration::from_secs(3);

fn answer<B>(request: Request<B>, public: &PublicKey) -> Response<Full<Bytes>> {
    let mut response = Response::default();
    let mut values = request.headers().get_all(AUTHORIZATION).iter();
    let credential = values
        .next()
        .and_then(|h| h.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    if values.next().is_some()
        || !credential.is_some_and(|value| {
            now()
                .and_then(|at| public.authorize(value, at))
                .is_ok_and(|valid| valid)
        })
    {
        *response.status_mut() = StatusCode::UNAUTHORIZED;
        return response;
    }
    let body = match (request.method(), request.uri().path()) {
        (&Method::GET, DISCOVERY) => json!({"issuer":ISSUER,"jwks_uri":format!("{ISSUER}{JWKS}")}),
        (&Method::GET, JWKS) => public.jwks(),
        _ => {
            *response.status_mut() = StatusCode::NOT_FOUND;
            return response;
        }
    };
    response.headers_mut().insert(
        CONTENT_TYPE,
        "application/json".parse().expect("valid content type"),
    );
    *response.body_mut() = Full::new(Bytes::from(body.to_string()));
    response
}

async fn exchange(stream: TcpStream, tls: TlsAcceptor, public: Arc<PublicKey>) -> Result<()> {
    let io = TokioIo::new(tls.accept(stream).await?);
    let service = service_fn(move |request| {
        std::future::ready(Ok::<_, Infallible>(answer(request, &public)))
    });
    http1::Builder::new()
        .keep_alive(false)
        .max_buf_size(8192)
        .serve_connection(io, service)
        .await?;
    Ok(())
}

pub async fn serve(root: &Path, address: SocketAddr) -> Result<()> {
    let publisher = publish(root, now()?)?;
    let tls = TlsAcceptor::from(Arc::new(publisher.authority.tls.clone()));
    let public = Arc::new(publisher.authority.public_key());
    let listener = TcpListener::bind(address).await?;
    let mut requests = JoinSet::new();
    let renew = sleep(Duration::from_secs(LIFETIME / 2));
    tokio::pin!(renew);
    loop {
        tokio::select! {
            _ = &mut renew => {
                publisher.renew(root, now()?)?;
                renew.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(LIFETIME / 2));
            }
            Some(result) = requests.join_next(), if !requests.is_empty() => {
                result?;
            }
            incoming = listener.accept(), if requests.len() < 32 => {
                let (stream, _) = incoming?;
                let tls = tls.clone();
                let public = public.clone();
                requests.spawn(async move {
                    if !matches!(timeout(LIMIT, exchange(stream, tls, public)).await, Ok(Ok(()))) {
                        eprintln!("discovery connection failed");
                    }
                });
            }
        }
    }
}

pub async fn check(root: &Path, address: SocketAddr) -> Result<()> {
    if !address.ip().is_loopback() {
        return Err("check requires loopback".into());
    }
    let renewed = fs::read_to_string(root.join("state/renewed"))?.parse()?;
    if now()?
        .checked_sub(renewed)
        .is_none_or(|age| age >= LIFETIME)
    {
        return Err("renewal overdue".into());
    }
    let plan = read_plan(root)?;
    let service = plan
        .keys()
        .find(|name| receiver(name))
        .ok_or("no receiver")?;
    let identity = root.join(service).join("identity");
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(identity.join("ca.crt"))?)?;
    let client =
        ClientConfig::builder_with_provider(rustls::crypto::aws_lc_rs::default_provider().into())
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
    let request = Request::get(JWKS)
        .header("Host", "kubernetes.default.svc")
        .header(
            AUTHORIZATION,
            format!("Bearer {}", fs::read_to_string(identity.join("token"))?),
        )
        .body(Empty::<Bytes>::new())?;
    timeout(LIMIT, async {
        let stream = TcpStream::connect(address).await?;
        let tls = TlsConnector::from(Arc::new(client))
            .connect("kubernetes.default.svc".try_into()?, stream)
            .await?;
        let (mut sender, connection) = client::conn::http1::handshake(TokioIo::new(tls)).await?;
        let (response, _) = tokio::try_join!(sender.send_request(request), connection)?;
        if response.status() != StatusCode::OK {
            return Err("discovery unavailable".into());
        }
        Ok(())
    })
    .await?
}
