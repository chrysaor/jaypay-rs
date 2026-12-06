use std::{
    fmt,
    sync::{Arc, Mutex},
};

use jaypay_common::metrics::Metrics;
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{MetricType, gauge::ConstGauge},
};

use crate::domain::UnpaidOfReason;

pub const UNPAID_PAYMENTS: &str = "jaypay_settlement_unpaid_payments";
pub const UNPAID_PAYMENTS_HELP: &str =
    "Paid payments that no settlement run has paid out, by the reason they wait, at the last read";
pub const OLDEST_UNPAID_PAYMENT_AGE: &str = "jaypay_settlement_oldest_unpaid_payment_age_seconds";
pub const OLDEST_UNPAID_PAYMENT_AGE_HELP: &str = "Seconds since the oldest paid payment that no settlement run has paid out was paid, by the reason it waits, 0 when none waits";

#[derive(Clone, Debug, Default)]
pub struct UnpaidGauges(Arc<Mutex<Vec<UnpaidOfReason>>>);

impl UnpaidGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub fn report(&self, unpaid: Vec<UnpaidOfReason>) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = unpaid;
    }
}

impl Collector for UnpaidGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let unpaid = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if unpaid.is_empty() {
            return Ok(());
        }
        let mut payments = encoder.encode_descriptor(
            UNPAID_PAYMENTS,
            UNPAID_PAYMENTS_HELP,
            None,
            MetricType::Gauge,
        )?;
        for of_reason in unpaid.iter() {
            ConstGauge::new(of_reason.payments)
                .encode(payments.encode_family(&[("reason", of_reason.reason.as_str())])?)?;
        }
        let mut ages = encoder.encode_descriptor(
            OLDEST_UNPAID_PAYMENT_AGE,
            OLDEST_UNPAID_PAYMENT_AGE_HELP,
            None,
            MetricType::Gauge,
        )?;
        for of_reason in unpaid.iter() {
            ConstGauge::new(of_reason.oldest_age_seconds)
                .encode(ages.encode_family(&[("reason", of_reason.reason.as_str())])?)?;
        }
        Ok(())
    }
}
