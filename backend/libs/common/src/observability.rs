use std::{fmt, io::Write, sync::OnceLock};

use opentelemetry::{
    global,
    trace::{TraceContextExt, TracerProvider},
};
use opentelemetry_otlp::SpanExporter;
use opentelemetry_sdk::{Resource, propagation::TraceContextPropagator, trace::SdkTracerProvider};
use serde_json::{Map, Value};
use tracing::{
    Event, Level, Metadata, Subscriber,
    dispatcher::WeakDispatch,
    field::{Field, Visit},
    level_filters::LevelFilter,
};
use tracing_subscriber::{
    Layer,
    filter::{Targets, filter_fn},
    fmt::{
        MakeWriter,
        format::Writer,
        time::{FormatTime, SystemTime},
    },
    layer::{Context, SubscriberExt},
    registry::LookupSpan,
    util::SubscriberInitExt,
};

pub struct Telemetry {
    provider: SdkTracerProvider,
}

impl Drop for Telemetry {
    fn drop(&mut self) {
        if let Err(error) = self.provider.shutdown() {
            eprintln!("the last spans were not exported: {error}");
        }
    }
}

pub fn init(service: &'static str) -> Result<Telemetry, Box<dyn std::error::Error>> {
    let exporter = SpanExporter::builder().with_http().build()?;
    let provider = SdkTracerProvider::builder()
        .with_resource(Resource::builder().with_service_name(service).build())
        .with_batch_exporter(exporter)
        .build();
    global::set_text_map_propagator(TraceContextPropagator::new());
    let filter = match std::env::var("RUST_LOG") {
        Ok(directives) => directives.parse::<Targets>()?,
        Err(_) => Targets::new().with_default(LevelFilter::INFO),
    };
    subscriber(provider.tracer(service), std::io::stdout, filter).try_init()?;
    Ok(Telemetry { provider })
}

fn subscriber<T, W>(tracer: T, writer: W, levels: Targets) -> impl Subscriber + Send + Sync
where
    T: opentelemetry::trace::Tracer + Send + Sync + 'static,
    T::Span: Send + Sync,
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let traced = levels.clone();
    let written = levels.clone();
    tracing_subscriber::registry()
        .with(
            tracing_opentelemetry::layer()
                .with_tracer(tracer)
                .with_filter(filter_fn(move |metadata| in_a_trace(&traced, metadata))),
        )
        .with(
            JsonLines::new(writer).with_filter(filter_fn(move |metadata| {
                if metadata.is_span() {
                    in_a_trace(&written, metadata)
                } else {
                    levels.would_enable(metadata.target(), metadata.level())
                }
            })),
        )
}

fn in_a_trace(levels: &Targets, metadata: &Metadata<'_>) -> bool {
    *metadata.level() <= Level::INFO || levels.would_enable(metadata.target(), metadata.level())
}

pub struct JsonLines<W> {
    writer: W,
    dispatch: OnceLock<WeakDispatch>,
}

impl<W> JsonLines<W> {
    pub fn new(writer: W) -> Self {
        Self {
            writer,
            dispatch: OnceLock::new(),
        }
    }

    fn trace_of(&self, span: &tracing::span::Id) -> Option<(String, String)> {
        let dispatch = self.dispatch.get()?.upgrade()?;
        let context = tracing_opentelemetry::get_otel_context(span, &dispatch)?;
        let span = context.span();
        let span = span.span_context();
        span.is_valid()
            .then(|| (span.trace_id().to_string(), span.span_id().to_string()))
    }
}

impl<S, W> Layer<S> for JsonLines<W>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'a> MakeWriter<'a> + 'static,
{
    fn on_register_dispatch(&self, subscriber: &tracing::Dispatch) {
        let _ = self.dispatch.set(subscriber.downgrade());
    }

    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        let mut line = Map::new();
        let mut timestamp = String::new();
        if SystemTime
            .format_time(&mut Writer::new(&mut timestamp))
            .is_ok()
        {
            line.insert("timestamp".into(), timestamp.into());
        }
        line.insert("level".into(), event.metadata().level().as_str().into());
        line.insert("target".into(), event.metadata().target().into());
        let mut fields = Fields::default();
        event.record(&mut fields);
        line.insert("message".into(), fields.message.unwrap_or_default().into());
        if !fields.values.is_empty() {
            line.insert("fields".into(), fields.values.into());
        }
        if let Some((trace_id, span_id)) = context
            .event_span(event)
            .and_then(|span| self.trace_of(&span.id()))
        {
            line.insert("trace_id".into(), trace_id.into());
            line.insert("span_id".into(), span_id.into());
        }
        let Ok(mut text) = serde_json::to_vec(&line) else {
            return;
        };
        text.push(b'\n');
        let _ = self
            .writer
            .make_writer_for(event.metadata())
            .write_all(&text);
    }
}

#[derive(Default)]
struct Fields {
    message: Option<String>,
    values: Map<String, Value>,
}

impl Fields {
    fn put(&mut self, field: &Field, value: Value) {
        if field.name() == "message" {
            self.message = Some(match value {
                Value::String(text) => text,
                other => other.to_string(),
            });
        } else {
            self.values.insert(field.name().into(), value);
        }
    }
}

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.put(field, format!("{value:?}").into());
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.put(field, value.into());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.put(field, value.into());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.put(field, value.into());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.put(field, value.into());
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.put(field, value.into());
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.put(field, value.to_string().into());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tracing::{debug, info, info_span, warn};

    use super::*;

    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);

    impl Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Lines {
        type Writer = Lines;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    impl Lines {
        fn read(&self) -> Vec<Value> {
            String::from_utf8(self.0.lock().unwrap().clone())
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }
    }

    #[test]
    fn writes_one_json_line_per_event_with_the_ids_of_its_trace() {
        let lines = Lines::default();
        let provider = SdkTracerProvider::builder().build();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test")))
            .with(JsonLines::new(lines.clone()));

        tracing::subscriber::with_default(subscriber, || {
            warn!("outside every span");
            info_span!("request").in_scope(|| info!(members = 2, address = "Seocho", "summed"));
        });

        let lines = lines.read();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["level"], "WARN");
        assert_eq!(lines[0]["message"], "outside every span");
        assert!(lines[0].get("trace_id").is_none());
        assert_eq!(lines[1]["message"], "summed");
        assert_eq!(lines[1]["fields"]["members"], 2);
        assert_eq!(lines[1]["fields"]["address"], "Seocho");
        assert_eq!(lines[1]["trace_id"].as_str().unwrap().len(), 32);
        assert_eq!(lines[1]["span_id"].as_str().unwrap().len(), 16);
        assert!(lines[1]["timestamp"].as_str().unwrap().ends_with('Z'));
    }

    #[test]
    fn a_level_above_info_keeps_the_trace_and_drops_the_lines_below_it() {
        let lines = Lines::default();
        let provider = SdkTracerProvider::builder().build();
        let levels = Targets::new().with_default(LevelFilter::WARN);

        tracing::subscriber::with_default(
            subscriber(provider.tracer("test"), lines.clone(), levels),
            || {
                info_span!("request").in_scope(|| {
                    info!("not written");
                    warn!("written inside the request");
                });
            },
        );

        let lines = lines.read();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0]["message"], "written inside the request");
        assert_eq!(lines[0]["trace_id"].as_str().unwrap().len(), 32);
        assert_eq!(lines[0]["span_id"].as_str().unwrap().len(), 16);
    }

    #[test]
    fn a_level_for_one_target_writes_its_debug_lines_and_no_others() {
        let lines = Lines::default();
        let provider = SdkTracerProvider::builder().build();
        let levels: Targets = format!("info,{}=debug", module_path!()).parse().unwrap();

        tracing::subscriber::with_default(
            subscriber(provider.tracer("test"), lines.clone(), levels),
            || {
                debug!("of this module");
                debug!(target: "another", "of another module");
                info!(target: "another", "at the default level");
            },
        );

        let written = lines
            .read()
            .iter()
            .map(|line| line["message"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(written, ["of this module", "at the default level"]);
    }
}
