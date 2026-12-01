use std::collections::HashMap;

use opentelemetry::global;
use tracing::Span;
use tracing_opentelemetry::OpenTelemetrySpanExt;

pub fn carried() -> HashMap<String, String> {
    let mut carrier = HashMap::new();
    global::get_text_map_propagator(|propagator| {
        propagator.inject_context(&Span::current().context(), &mut carrier)
    });
    carrier
}

pub fn continued(span: Span, carrier: &HashMap<String, String>) -> Span {
    let _ = span.set_parent(global::get_text_map_propagator(|propagator| {
        propagator.extract(carrier)
    }));
    span
}
