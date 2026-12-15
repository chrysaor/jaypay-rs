use std::{
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use outlast::{deadline::Overdue, outbox::Waiting};
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{MetricType, gauge::ConstGauge},
};
use sqlx::PgPool;

use crate::metrics::Metrics;

#[derive(Clone, Debug, Default)]
pub struct OutlastGauges(Arc<Mutex<Option<(Waiting, Overdue)>>>);

impl OutlastGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub async fn read(&self, pool: &PgPool) -> Result<(), sqlx::Error> {
        let found = (
            outlast::outbox::waiting(pool).await?,
            outlast::deadline::overdue(pool).await?,
        );
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(found);
        Ok(())
    }
}

fn seconds(age: Option<Duration>) -> f64 {
    age.unwrap_or_default().as_secs_f64()
}

fn gauge(
    encoder: &mut DescriptorEncoder,
    name: &str,
    help: &str,
    value: f64,
) -> Result<(), fmt::Error> {
    ConstGauge::new(value).encode(encoder.encode_descriptor(name, help, None, MetricType::Gauge)?)
}

impl Collector for OutlastGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let Some((outbox, deadlines)) = *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        else {
            return Ok(());
        };
        gauge(
            &mut encoder,
            "jaypay_outbox_messages",
            "Messages in outlast_outbox that are not sent yet",
            outbox.messages as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_outbox_oldest_message_age_seconds",
            "Time since the oldest message in outlast_outbox was published, 0 when it is empty",
            seconds(outbox.oldest),
        )?;
        gauge(
            &mut encoder,
            "jaypay_deadlines_failed",
            "Deadlines in outlast_deadline that used all their attempts and never run again",
            deadlines.failed as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_deadline_oldest_overdue_seconds",
            "Time since the oldest deadline that can still run was first due, which a retry does not reset, 0 when none was due yet",
            seconds(deadlines.oldest),
        )
    }
}
