use std::{
    fmt,
    sync::{Arc, Mutex, OnceLock, atomic::AtomicU64},
    time::Duration,
};

use axum::http::{Method, StatusCode};
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeLabelSet, EncodeMetric, text::encode},
    metrics::{
        counter::Counter,
        family::Family,
        gauge::ConstGauge,
        histogram::{Histogram, exponential_buckets},
    },
    registry::Registry,
};

pub use prometheus_client::metrics::gauge::Gauge;

use crate::{
    database::{self, Database},
    workers::Workers,
};

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Exchange {
    method: String,
    uri: String,
    status: String,
    outcome: String,
}

type Timings = Family<Exchange, Histogram, fn() -> Histogram>;

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Partition {
    group: String,
    topic: String,
    partition: i32,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Subscribed {
    group: String,
    topic: String,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Topic {
    topic: String,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Reason {
    reason: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Step {
    flow_type: &'static str,
    step: &'static str,
    outcome: &'static str,
    reason: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Repeated {
    request: &'static str,
    answer: &'static str,
}

#[derive(Clone)]
pub struct Metrics {
    registry: Arc<Mutex<Registry>>,
    server: Timings,
    client: Timings,
    handled: Family<Partition, Counter>,
    behind: Family<Partition, Gauge>,
    partitions_read: Family<Subscribed, Gauge>,
    loop_turned: Family<Subscribed, Gauge<f64, AtomicU64>>,
    parked: Family<Partition, Counter>,
    started_after_removed_records: Family<Partition, Counter>,
    produced: Family<Topic, Counter>,
    dropped: Family<Reason, Counter>,
    refused_callers: Family<Reason, Counter>,
    steps: Family<Step, Counter>,
    repeats: Family<Repeated, Counter>,
    database: Arc<OnceLock<Database>>,
    gauges: Gauges,
    workers: Workers,
}

type Gauges = Arc<Mutex<Vec<(&'static str, &'static str, Gauge)>>>;

#[derive(Debug)]
struct ServiceGauges(Gauges);

impl Collector for ServiceGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let gauges = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (name, help, gauge) in gauges.iter() {
            gauge.encode(encoder.encode_descriptor(name, help, None, gauge.metric_type())?)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct PoolGauges(Arc<OnceLock<Database>>);

impl Collector for PoolGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let Some(database) = self.0.get() else {
            return Ok(());
        };
        let usage = database.usage();
        for (name, help, value) in [
            (
                "db_pool_connections_active",
                "Database connections in use",
                usage.active,
            ),
            (
                "db_pool_connections_idle",
                "Database connections open and unused",
                usage.idle,
            ),
            (
                "db_pool_connections_pending",
                "Callers waiting for a database connection",
                usage.pending,
            ),
            (
                "db_pool_connections_max",
                "Database connections the pool opens at most",
                usage.max,
            ),
        ] {
            let gauge = ConstGauge::new(value);
            gauge.encode(encoder.encode_descriptor(name, help, None, gauge.metric_type())?)?;
        }
        Ok(())
    }
}

impl Default for Metrics {
    fn default() -> Self {
        let server = Timings::new_with_constructor(timing as fn() -> Histogram);
        let client = Timings::new_with_constructor(timing as fn() -> Histogram);
        let handled = Family::<Partition, Counter>::default();
        let behind = Family::<Partition, Gauge>::default();
        let partitions_read = Family::<Subscribed, Gauge>::default();
        let loop_turned = Family::<Subscribed, Gauge<f64, AtomicU64>>::default();
        let parked = Family::<Partition, Counter>::default();
        let started_after_removed_records = Family::<Partition, Counter>::default();
        let produced = Family::<Topic, Counter>::default();
        let dropped = Family::<Reason, Counter>::default();
        let refused_callers = Family::<Reason, Counter>::default();
        let steps = Family::<Step, Counter>::default();
        let repeats = Family::<Repeated, Counter>::default();
        let database = Arc::new(OnceLock::new());
        let gauges = Gauges::default();
        let workers = Workers::default();
        let mut registry = Registry::default();
        registry.register_collector(Box::new(workers.clone()));
        registry.register_collector(Box::new(PoolGauges(database.clone())));
        registry.register_collector(Box::new(ServiceGauges(gauges.clone())));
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
        registry.register(
            "kafka_consumer_records_handled",
            "Records of a Kafka partition this service handled",
            handled.clone(),
        );
        registry.register(
            "kafka_consumer_records_behind",
            "Records of a Kafka partition this service has not handled yet",
            behind.clone(),
        );
        registry.register(
            "kafka_consumer_partitions_read",
            "Partitions of a Kafka topic the group gave this service to read",
            partitions_read.clone(),
        );
        registry.register(
            "kafka_consumer_loop_turned_seconds",
            "Unix time at which the loop that reads a Kafka topic in this service last turned",
            loop_turned.clone(),
        );
        registry.register(
            "kafka_consumer_records_parked",
            "Records of a Kafka partition this service parked because their handler does not take them",
            parked.clone(),
        );
        registry.register(
            "kafka_consumer_starts_after_removed_records",
            "Times this service started to read a Kafka partition after Kafka had removed records its group has no proof of having read",
            started_after_removed_records.clone(),
        );
        registry.register(
            "kafka_producer_records_sent",
            "Records Kafka took from this service",
            produced.clone(),
        );
        registry.register(
            "flow_steps_dropped",
            "Flow steps this service did not send to Kafka",
            dropped.clone(),
        );
        registry.register(
            "service_identity_refusals",
            "Requests this service refused because the caller did not prove its name or may not call the route",
            refused_callers.clone(),
        );
        registry.register(
            "jaypay_flow_steps",
            "Flow steps this service reached, by flow, step, outcome and reason",
            steps.clone(),
        );
        registry.register(
            "jaypay_repeated_requests",
            "Requests this service received again under a request id it already held, by request and answer",
            repeats.clone(),
        );
        registry.register(
            "db_pool_timeouts",
            "Callers that got no database connection within the wait of the pool",
            database::timeouts(),
        );
        registry.register(
            "db_lock_timeouts",
            "Statements that ended because a lock was not given within the wait for a lock",
            database::lock_timeouts(),
        );
        registry.register(
            "db_deadlocks",
            "Transactions that PostgreSQL ended to break a deadlock",
            database::deadlocks(),
        );
        registry.register(
            "db_statement_timeouts",
            "Statements that PostgreSQL ended because they ran longer than the time limit of a statement",
            database::statement_timeouts(),
        );
        registry.register(
            "db_transaction_timeouts",
            "Transactions that PostgreSQL ended because they ran longer than the time limit of a transaction",
            database::transaction_timeouts(),
        );
        Self {
            registry: Arc::new(Mutex::new(registry)),
            server,
            client,
            handled,
            behind,
            partitions_read,
            loop_turned,
            parked,
            started_after_removed_records,
            produced,
            dropped,
            refused_callers,
            steps,
            repeats,
            database,
            gauges,
            workers,
        }
    }
}

impl Metrics {
    pub fn encode(&self) -> String {
        let mut text = String::new();
        let registry = self
            .registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        encode(&mut text, &registry).expect("writing to a String does not fail");
        text
    }

    pub fn gauge(&self, name: &'static str, help: &'static str) -> Gauge {
        let gauge = Gauge::default();
        self.gauges
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((name, help, gauge.clone()));
        gauge
    }

    pub fn workers(&self) -> Workers {
        self.workers.clone()
    }

    pub fn collect(&self, collector: impl Collector) {
        self.registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .register_collector(Box::new(collector));
    }

    pub(crate) fn watch(&self, database: &Database) {
        if self.database.set(database.clone()).is_ok() {
            let mut registry = self
                .registry
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            registry.register(
                "db_pool_wait_seconds",
                "Time a caller waited for a database connection, for a connection or a transaction it asked the pool for",
                database.waits(),
            );
            registry.register(
                "db_oldest_transaction_seconds",
                "Age of the oldest transaction that is open in the database of the service, 0 without one",
                database.oldest_transaction(),
            );
            registry.register(
                "db_queue_dead_rows",
                "Dead rows that PostgreSQL has not removed from a queue table yet",
                database.dead_rows(),
            );
        }
    }

    pub(crate) fn handled(&self, group: &str, topic: &str, partition: i32) {
        self.handled
            .get_or_create(&of(group, topic, partition))
            .inc();
    }

    pub(crate) fn parked(&self, group: &str, topic: &str, partition: i32) {
        self.parked
            .get_or_create(&of(group, topic, partition))
            .inc();
    }

    pub(crate) fn started_after_removed_records(&self, group: &str, topic: &str, partition: i32) {
        self.started_after_removed_records
            .get_or_create(&of(group, topic, partition))
            .inc();
    }

    pub(crate) fn behind(&self, group: &str, topic: &str, partition: i32, records: i64) {
        self.behind
            .get_or_create(&of(group, topic, partition))
            .set(records.max(0));
    }

    pub(crate) fn partitions_read(&self, group: &str, topic: &str, partitions: usize) {
        self.partitions_read
            .get_or_create(&Subscribed {
                group: group.to_owned(),
                topic: topic.to_owned(),
            })
            .set(i64::try_from(partitions).unwrap_or(i64::MAX));
    }

    pub(crate) fn loop_turned(&self, group: &str, topic: &str, at: f64) {
        self.loop_turned
            .get_or_create(&Subscribed {
                group: group.to_owned(),
                topic: topic.to_owned(),
            })
            .set(at);
    }

    pub(crate) fn produced(&self, topic: &str) {
        self.produced
            .get_or_create(&Topic {
                topic: topic.to_owned(),
            })
            .inc();
    }

    pub(crate) fn dropped(&self, reason: &'static str) {
        self.dropped.get_or_create(&Reason { reason }).inc();
    }

    pub(crate) fn refused_caller(&self, reason: &'static str) {
        self.refused_callers.get_or_create(&Reason { reason }).inc();
    }

    pub(crate) fn stepped(
        &self,
        flow_type: &'static str,
        step: &'static str,
        outcome: &'static str,
        reason: Option<&'static str>,
    ) {
        self.steps
            .get_or_create(&Step {
                flow_type,
                step,
                outcome,
                reason: reason.unwrap_or_default(),
            })
            .inc();
    }

    pub(crate) fn repeated(&self, request: &'static str, answer: &'static str) {
        self.repeats
            .get_or_create(&Repeated { request, answer })
            .inc();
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

fn of(group: &str, topic: &str, partition: i32) -> Partition {
    Partition {
        group: group.to_owned(),
        topic: topic.to_owned(),
        partition,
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

    #[test]
    fn writes_a_gauge_of_the_service_with_the_value_it_holds_when_scraped() {
        let metrics = Metrics::default();
        let gauge = metrics.gauge("jaypay_things_stopped", "1 while things stop");
        gauge.set(1);

        let text = metrics.encode();

        assert!(text.contains("# HELP jaypay_things_stopped 1 while things stop\n"));
        assert!(text.contains("# TYPE jaypay_things_stopped gauge\n"));
        assert!(text.contains("\njaypay_things_stopped 1\n"));

        gauge.set(0);
        assert!(metrics.encode().contains("\njaypay_things_stopped 0\n"));
    }

    #[derive(Debug)]
    struct Ages;

    impl Collector for Ages {
        fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
            let mut family = encoder.encode_descriptor(
                "jaypay_thing_age_seconds",
                "Age of the oldest thing",
                None,
                prometheus_client::metrics::MetricType::Gauge,
            )?;
            ConstGauge::new(1.5).encode(family.encode_family(&[("kind", "old")])?)?;
            ConstGauge::new(0.0).encode(family.encode_family(&[("kind", "new")])?)
        }
    }

    #[test]
    fn writes_what_a_collector_of_the_service_encodes_when_scraped() {
        let metrics = Metrics::default();
        assert!(!metrics.encode().contains("jaypay_thing_age_seconds"));

        metrics.collect(Ages);

        let text = metrics.encode();
        assert!(text.contains("# TYPE jaypay_thing_age_seconds gauge\n"));
        assert!(text.contains("\njaypay_thing_age_seconds{kind=\"old\"} 1.5\n"));
        assert!(text.contains("\njaypay_thing_age_seconds{kind=\"new\"} 0.0\n"));
    }
}
