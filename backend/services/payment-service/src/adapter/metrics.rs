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

use crate::domain::{ReconciliationGauges, UnpaidOfReason};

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

pub const MISMATCHED_MERCHANTS: &str = "jaypay_merchant_reconciliation_mismatched_merchants";
pub const MISMATCHED_MERCHANTS_HELP: &str =
    "Merchants with an open mismatch between their payments and the ledger, so their payouts wait";
pub const OLDEST_MISMATCH_AGE: &str = "jaypay_merchant_reconciliation_oldest_mismatch_age_seconds";
pub const OLDEST_MISMATCH_AGE_HELP: &str = "Seconds since the oldest open mismatch between the payments and the ledger was first seen, 0 when none";
pub const MERCHANTS_RECONCILED_AT: &str = "jaypay_merchant_reconciliation_timestamp_seconds";
pub const MERCHANTS_RECONCILED_AT_HELP: &str =
    "When a reconciliation of the payments of each merchant with the ledger last ended";

pub const MERCHANT_RECONCILE_EVERY: &str = "jaypay_merchant_reconciliation_every_seconds";
pub const MERCHANT_RECONCILE_EVERY_HELP: &str = "Seconds between two scheduled reconciliations of the payments of each merchant, as stored at the last read";

#[derive(Clone, Copy, Debug, Default)]
struct ReconciliationReport {
    gauges: Option<ReconciliationGauges>,
    every_seconds: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct MerchantReconciliationGauges(Arc<Mutex<ReconciliationReport>>);

impl MerchantReconciliationGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub fn report(&self, gauges: ReconciliationGauges) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .gauges = Some(gauges);
    }

    pub fn report_every(&self, seconds: i64) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .every_seconds = Some(seconds);
    }
}

impl Collector for MerchantReconciliationGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let report = *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(seconds) = report.every_seconds {
            ConstGauge::new(seconds).encode(encoder.encode_descriptor(
                MERCHANT_RECONCILE_EVERY,
                MERCHANT_RECONCILE_EVERY_HELP,
                None,
                MetricType::Gauge,
            )?)?;
        }
        let Some(gauges) = report.gauges else {
            return Ok(());
        };
        ConstGauge::new(gauges.mismatched_merchants).encode(encoder.encode_descriptor(
            MISMATCHED_MERCHANTS,
            MISMATCHED_MERCHANTS_HELP,
            None,
            MetricType::Gauge,
        )?)?;
        ConstGauge::new(gauges.oldest_mismatch_age_seconds).encode(encoder.encode_descriptor(
            OLDEST_MISMATCH_AGE,
            OLDEST_MISMATCH_AGE_HELP,
            None,
            MetricType::Gauge,
        )?)?;
        if let Some(reconciled_at) = gauges.reconciled_at {
            ConstGauge::new(reconciled_at.unix_timestamp()).encode(encoder.encode_descriptor(
                MERCHANTS_RECONCILED_AT,
                MERCHANTS_RECONCILED_AT_HELP,
                None,
                MetricType::Gauge,
            )?)?;
        }
        Ok(())
    }
}
