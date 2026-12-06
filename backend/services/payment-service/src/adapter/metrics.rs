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

use crate::domain::{PayoutsToHandle, UnpaidOfReason};

pub const UNPAID_PAYMENTS: &str = "jaypay_settlement_unpaid_payments";
pub const UNPAID_PAYMENTS_HELP: &str =
    "Paid payments that no settlement run has paid out, by the reason they wait, at the last read";
pub const OLDEST_UNPAID_PAYMENT_AGE: &str = "jaypay_settlement_oldest_unpaid_payment_age_seconds";
pub const OLDEST_UNPAID_PAYMENT_AGE_HELP: &str = "Seconds since the oldest paid payment that no settlement run has paid out was paid, by the reason it waits, 0 when none waits";

pub const PAYOUTS_TO_HANDLE: &str = "jaypay_settlement_payouts_to_handle";
pub const PAYOUTS_TO_HANDLE_HELP: &str = "Payouts a person has to look at, by situation: PROCESSING_OVERDUE the bank has processed longer than PAYOUT_PROCESSING_ALERT_SECONDS, NEEDS_REVIEW nobody could ask the bank for longer than PAYOUT_UNANSWERED_REVIEW_SECONDS, PAID_DESPITE_REFUSAL the bank refused although the money moved and nobody acknowledged it";

#[derive(Clone, Debug, Default)]
struct Read {
    unpaid: Vec<UnpaidOfReason>,
    to_handle: Vec<PayoutsToHandle>,
}

#[derive(Clone, Debug, Default)]
pub struct UnpaidGauges(Arc<Mutex<Read>>);

impl UnpaidGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub fn report(&self, unpaid: Vec<UnpaidOfReason>) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .unpaid = unpaid;
    }

    pub fn report_to_handle(&self, to_handle: Vec<PayoutsToHandle>) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .to_handle = to_handle;
    }
}

impl Collector for UnpaidGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let read = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !read.to_handle.is_empty() {
            let mut payouts = encoder.encode_descriptor(
                PAYOUTS_TO_HANDLE,
                PAYOUTS_TO_HANDLE_HELP,
                None,
                MetricType::Gauge,
            )?;
            for of_situation in read.to_handle.iter() {
                ConstGauge::new(of_situation.payouts).encode(
                    payouts.encode_family(&[("situation", of_situation.situation.as_str())])?,
                )?;
            }
        }
        let unpaid = &read.unpaid;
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
