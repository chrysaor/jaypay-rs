use std::{sync::Arc, time::Duration};

use axum::http::{Method, StatusCode};
use prometheus_client::{
    encoding::{EncodeLabelSet, text::encode},
    metrics::{
        family::Family,
        histogram::{Histogram, exponential_buckets},
    },
    registry::Registry,
};

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Exchange {
    method: String,
    uri: String,
    status: String,
    outcome: String,
}

type Timings = Family<Exchange, Histogram, fn() -> Histogram>;

#[derive(Clone)]
pub struct Metrics {
    registry: Arc<Registry>,
    server: Timings,
    client: Timings,
}

impl Default for Metrics {
    fn default() -> Self {
        let server = Timings::new_with_constructor(timing as fn() -> Histogram);
        let client = Timings::new_with_constructor(timing as fn() -> Histogram);
        let mut registry = Registry::default();
        registry.register(
            "http_server_requests_seconds",
            "Requests this service answered",
            server.clone(),
        );
        registry.register(
            "http_client_requests_seconds",
            "Requests this service sent to another service",
            client.clone(),
        );
        Self {
            registry: Arc::new(registry),
            server,
            client,
        }
    }
}

impl Metrics {
    pub fn encode(&self) -> String {
        let mut text = String::new();
        encode(&mut text, &self.registry).expect("writing to a String does not fail");
        text
    }

    pub(crate) fn answered(&self, method: &Method, uri: &str, status: StatusCode, took: Duration) {
        observe(&self.server, method, uri, Some(status), took);
    }

    pub(crate) fn sent(
        &self,
        method: &Method,
        uri: &str,
        status: Option<StatusCode>,
        took: Duration,
    ) {
        observe(&self.client, method, uri, status, took);
    }
}

fn timing() -> Histogram {
    Histogram::new(exponential_buckets(0.005, 2.0, 12))
}

fn observe(
    timings: &Timings,
    method: &Method,
    uri: &str,
    status: Option<StatusCode>,
    took: Duration,
) {
    let exchange = Exchange {
        method: method.to_string(),
        uri: uri.to_owned(),
        status: status.map_or_else(
            || "IO_ERROR".to_owned(),
            |status| status.as_u16().to_string(),
        ),
        outcome: status.map_or("UNKNOWN", outcome).to_owned(),
    };
    timings.get_or_create(&exchange).observe(took.as_secs_f64());
}

fn outcome(status: StatusCode) -> &'static str {
    match status.as_u16() {
        100..=199 => "INFORMATIONAL",
        200..=299 => "SUCCESS",
        300..=399 => "REDIRECTION",
        400..=499 => "CLIENT_ERROR",
        500..=599 => "SERVER_ERROR",
        _ => "UNKNOWN",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_timings_under_the_names_the_dashboards_read() {
        let metrics = Metrics::default();
        metrics.answered(
            &Method::POST,
            "/sum",
            StatusCode::SERVICE_UNAVAILABLE,
            Duration::from_millis(12),
        );
        metrics.sent(&Method::GET, "/members", None, Duration::from_millis(3));

        let text = metrics.encode();

        assert!(text.contains(
            r#"http_server_requests_seconds_count{method="POST",uri="/sum",status="503",outcome="SERVER_ERROR"} 1"#
        ));
        assert!(text.contains(r#"http_server_requests_seconds_sum{method="POST",uri="/sum",status="503",outcome="SERVER_ERROR"} 0.012"#));
        assert!(text.contains(
            r#"http_client_requests_seconds_count{method="GET",uri="/members",status="IO_ERROR",outcome="UNKNOWN"} 1"#
        ));
    }
}
