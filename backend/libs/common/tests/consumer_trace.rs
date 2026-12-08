mod support;

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use jaypay_common::consumer::{Consumer, Handler, Refused, Subscription};
use jaypay_common::metrics::Metrics;
use opentelemetry::{
    global,
    trace::{TraceContextExt, TracerProvider},
};
use opentelemetry_sdk::{propagation::TraceContextPropagator, trace::SdkTracerProvider};
use support::{create_topic, eventually, kafka, postgres, produce_with};
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::layer::SubscriberExt;

#[derive(Clone, Default)]
struct Traces(Arc<Mutex<Vec<String>>>);

impl Handler for Traces {
    async fn handle(&self, _: Option<&[u8]>) -> Result<(), Refused> {
        let context = tracing::Span::current().context();
        self.0
            .lock()
            .unwrap()
            .push(context.span().span_context().trace_id().to_string());
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn handles_a_record_in_the_trace_its_producer_wrote_into_the_headers() {
    let provider = SdkTracerProvider::builder().build();
    tracing::subscriber::set_global_default(
        tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test"))),
    )
    .unwrap();
    global::set_text_map_propagator(TraceContextPropagator::new());
    let (_kafka, broker) = kafka().await;
    let (_postgres, database) = postgres().await;
    create_topic(&broker, "traced.events", 1).await;
    let trace_id = "4bf92f3577b34da6a3ce929d0e0e4736";
    let headers = BTreeMap::from([(
        "traceparent".to_owned(),
        format!("00-{trace_id}-00f067aa0ba902b7-01").into_bytes(),
    )]);
    produce_with(&broker, "traced.events", 0, &["traced"], headers).await;
    let traces = Traces::default();

    let consumer = Consumer::start(
        Subscription::new("traced", "traced.events", &broker),
        database,
        &Metrics::default(),
        traces.clone(),
    );
    eventually("the record was handled", || {
        !traces.0.lock().unwrap().is_empty()
    })
    .await;
    consumer.stop();

    assert_eq!(*traces.0.lock().unwrap(), [trace_id]);
}
