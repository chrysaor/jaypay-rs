use std::collections::HashMap;

use jaypay_common::trace_context::{carried, continued};
use opentelemetry::{
    global,
    trace::{TraceContextExt, TracerProvider},
};
use opentelemetry_sdk::{propagation::TraceContextPropagator, trace::SdkTracerProvider};
use tracing::info_span;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::layer::SubscriberExt;

fn trace_id(span: &tracing::Span) -> String {
    span.context().span().span_context().trace_id().to_string()
}

#[test]
fn a_span_continued_from_what_another_span_carried_is_in_its_trace() {
    let provider = SdkTracerProvider::builder().build();
    tracing::subscriber::set_global_default(
        tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test"))),
    )
    .unwrap();
    global::set_text_map_propagator(TraceContextPropagator::new());
    let request = info_span!("request");
    let carrier: HashMap<String, String> = request.in_scope(carried);

    let step = continued(info_span!("step"), &carrier);
    let unrelated = continued(info_span!("unrelated"), &HashMap::new());

    assert_eq!(trace_id(&step), trace_id(&request));
    assert_ne!(trace_id(&unrelated), trace_id(&request));
}
