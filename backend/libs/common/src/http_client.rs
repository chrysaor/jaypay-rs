use std::{
    error::Error,
    fmt,
    time::{Duration, Instant},
};

use opentelemetry::global;
use opentelemetry_http::HeaderInjector;
use reqwest::{
    Client, StatusCode,
    header::{HeaderMap, HeaderValue},
};
pub use reqwest::{Method, RequestBuilder, Url};
use serde::{Serialize, de::DeserializeOwned};
use tracing::{Instrument, Span, field::Empty, info_span};
use tracing_opentelemetry::OpenTelemetrySpanExt;

use crate::{
    metrics::Metrics,
    staff::{SERVICE_HEADER, STAFF_HEADER},
};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub struct Reply<T> {
    pub status: StatusCode,
    pub body: Option<T>,
}

#[derive(Debug)]
pub struct RawReply {
    pub status: StatusCode,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub enum Unanswered {
    Transport(reqwest::Error),
    Unreadable(serde_json::Error),
}

impl fmt::Display for Unanswered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(error) => {
                write!(f, "{error}")?;
                let mut cause = error.source();
                while let Some(error) = cause {
                    write!(f, ": {error}")?;
                    cause = error.source();
                }
                Ok(())
            }
            Self::Unreadable(error) => {
                write!(f, "the answer is not the JSON that was expected: {error}")
            }
        }
    }
}

impl Error for Unanswered {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Transport(error) => Some(error),
            Self::Unreadable(error) => Some(error),
        }
    }
}

#[derive(Clone)]
pub struct HttpClient {
    client: Client,
    metrics: Metrics,
}

impl HttpClient {
    pub fn new(
        service: &'static str,
        metrics: Metrics,
        request_timeout: Duration,
    ) -> Result<Self, reqwest::Error> {
        let mut caller = HeaderMap::new();
        caller.insert(SERVICE_HEADER, HeaderValue::from_static(service));
        let client = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(request_timeout)
            .default_headers(caller)
            .build()?;
        Ok(Self { client, metrics })
    }

    pub async fn get<T: DeserializeOwned>(
        &self,
        base: &Url,
        route: &'static str,
        variables: &[&str],
    ) -> Result<Reply<T>, Unanswered> {
        self.send(Method::GET, base, route, variables, None::<&()>, None)
            .await
    }

    pub async fn post<B: Serialize, T: DeserializeOwned>(
        &self,
        base: &Url,
        route: &'static str,
        variables: &[&str],
        body: &B,
    ) -> Result<Reply<T>, Unanswered> {
        self.send(Method::POST, base, route, variables, Some(body), None)
            .await
    }

    pub async fn post_as_staff<B: Serialize, T: DeserializeOwned>(
        &self,
        base: &Url,
        route: &'static str,
        variables: &[&str],
        staff: &str,
        body: &B,
    ) -> Result<Reply<T>, Unanswered> {
        self.send(
            Method::POST,
            base,
            route,
            variables,
            Some(body),
            Some(staff),
        )
        .await
    }

    async fn send<B: Serialize, T: DeserializeOwned>(
        &self,
        method: Method,
        base: &Url,
        route: &'static str,
        variables: &[&str],
        body: Option<&B>,
        staff: Option<&str>,
    ) -> Result<Reply<T>, Unanswered> {
        let raw = self
            .exchange(method, base, route, variables, |request| {
                let request = match staff {
                    Some(staff) => request.header(STAFF_HEADER, staff),
                    None => request,
                };
                match body {
                    Some(body) => request.json(body),
                    None => request,
                }
            })
            .await?;
        let body = if raw.status.is_success() && !raw.body.trim_ascii().is_empty() {
            Some(serde_json::from_slice(&raw.body).map_err(Unanswered::Unreadable)?)
        } else {
            None
        };
        Ok(Reply {
            status: raw.status,
            body,
        })
    }

    pub async fn exchange(
        &self,
        method: Method,
        base: &Url,
        route: &'static str,
        variables: &[&str],
        prepare: impl FnOnce(RequestBuilder) -> RequestBuilder,
    ) -> Result<RawReply, Unanswered> {
        let url = resolve(base, route, variables);
        let span = info_span!(
            "http client",
            otel.name = %format_args!("{method} {route}"),
            otel.kind = "client",
            http.request.method = %method,
            url.full = %url,
            http.response.status_code = Empty,
        );
        let started = Instant::now();
        let mut status = None;
        let reply = async {
            let mut headers = HeaderMap::new();
            global::get_text_map_propagator(|propagator| {
                propagator.inject_context(
                    &Span::current().context(),
                    &mut HeaderInjector(&mut headers),
                )
            });
            let request = prepare(self.client.request(method.clone(), url).headers(headers));
            let response = request.send().await.map_err(Unanswered::Transport)?;
            status = Some(response.status());
            Span::current().record("http.response.status_code", response.status().as_u16());
            let answered = response.status();
            let body = response.bytes().await.map_err(|failure| {
                status = None;
                Unanswered::Transport(failure)
            })?;
            Ok(RawReply {
                status: answered,
                body: body.to_vec(),
            })
        }
        .instrument(span)
        .await;
        self.metrics.sent(&method, route, status, started.elapsed());
        reply
    }
}

fn resolve(base: &Url, route: &str, variables: &[&str]) -> Url {
    let mut url = base.clone();
    let mut variables = variables.iter();
    {
        let mut segments = url.path_segments_mut().expect("an http URL has a path");
        segments.pop_if_empty();
        for segment in route.trim_start_matches('/').split('/') {
            if segment.starts_with('{') {
                segments.push(
                    variables
                        .next()
                        .expect("a value for every variable of the route"),
                );
            } else {
                segments.push(segment);
            }
        }
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn counts_an_answer_cut_off_after_its_status_as_unanswered() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            let _ = stream.read(&mut request).await;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\n{\"a\"")
                .await
                .unwrap();
        });
        let metrics = Metrics::default();
        let client = HttpClient::new("test", metrics.clone(), REQUEST_TIMEOUT).unwrap();
        let base = Url::parse(&format!("http://{address}")).unwrap();

        let reply = client
            .get::<serde_json::Value>(&base, "/members/{id}", &["7"])
            .await;

        assert!(matches!(reply, Err(Unanswered::Transport(_))), "{reply:?}");
        let text = metrics.encode();
        assert!(
            text.contains(
                r#"http_client_requests_seconds_count{method="GET",uri="/members/{id}",status="IO_ERROR",outcome="UNKNOWN"} 1"#
            ),
            "{text}"
        );
    }

    #[test]
    fn puts_each_variable_into_one_encoded_segment() {
        let base = Url::parse("http://membership-service:8080").unwrap();

        let url = resolve(
            &base,
            "/memberships/address/{addressName}",
            &["Seo/cho 1?#"],
        );

        assert_eq!(
            url.as_str(),
            "http://membership-service:8080/memberships/address/Seo%2Fcho%201%3F%23"
        );
    }

    #[test]
    fn keeps_the_path_of_the_base_url() {
        let base = Url::parse("http://gateway/api/money/").unwrap();

        assert_eq!(
            resolve(&base, "/money/member-money", &[]).as_str(),
            "http://gateway/api/money/money/member-money"
        );
    }
}
