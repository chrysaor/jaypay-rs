mod support;

use opentelemetry::{global, trace::TracerProvider};
use opentelemetry_sdk::{propagation::TraceContextPropagator, trace::SdkTracerProvider};
use serde_json::json;
use support::{Aggregation, SUM, Services};
use tracing_subscriber::layer::SubscriberExt;

#[tokio::test]
async fn carries_the_trace_of_the_request_to_the_services_it_asks() {
    let provider = SdkTracerProvider::builder().build();
    tracing::subscriber::set_global_default(
        tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test"))),
    )
    .unwrap();
    global::set_text_map_propagator(TraceContextPropagator::new());
    let services = Services::default();
    services.member("Seocho", "7", 3000);
    let url = services.start().await;
    let aggregation = Aggregation::start(url.clone(), url).await;
    let trace_id = "4bf92f3577b34da6a3ce929d0e0e4736";

    aggregation
        .client()
        .post(format!("{}{SUM}", aggregation.service))
        .header("traceparent", format!("00-{trace_id}-00f067aa0ba902b7-01"))
        .json(&json!({"address": "Seocho"}))
        .send()
        .await
        .unwrap();

    let traceparents = services.traceparents();
    assert_eq!(traceparents.len(), 1);
    let parts: Vec<&str> = traceparents[0].split('-').collect();
    assert_eq!(parts[1], trace_id);
    assert_ne!(parts[2], "00f067aa0ba902b7");
}
