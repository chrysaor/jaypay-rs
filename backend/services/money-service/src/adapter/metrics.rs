use std::{
    fmt,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use jaypay_common::metrics::Metrics;
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{MetricType, gauge::ConstGauge},
};

use crate::domain::{Clearing, Reconciliation};

type Latest = Arc<Mutex<Option<(Reconciliation, SystemTime)>>>;

#[derive(Clone, Debug, Default)]
pub struct LedgerGauges(Latest);

impl LedgerGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub fn reconciled(&self, reconciliation: Reconciliation) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((reconciliation, SystemTime::now()));
    }
}

fn gauge(
    encoder: &mut DescriptorEncoder,
    name: &str,
    help: &str,
    value: f64,
) -> Result<(), fmt::Error> {
    ConstGauge::new(value).encode(encoder.encode_descriptor(name, help, None, MetricType::Gauge)?)
}

fn oldest_item_age_seconds(clearing: &Clearing) -> f64 {
    clearing.oldest_item_age_seconds.unwrap_or_default() as f64
}

impl Collector for LedgerGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let latest = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some((reconciliation, at)) = latest.as_ref() else {
            return Ok(());
        };
        gauge(
            &mut encoder,
            "jaypay_ledger_difference",
            "The bank and the clearing accounts less the wallets, the payables and the fee revenue, in won, 0 when the ledger reconciles",
            reconciliation.difference as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_ledger_unbalanced_entries",
            "Entries of the ledger whose lines do not add up to 0",
            reconciliation.unbalanced_entries as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_ledger_mismatched_wallets",
            "Wallets whose balance differs from their account in the ledger",
            reconciliation.mismatched_wallet_count as f64,
        )?;
        let mut ages = encoder.encode_descriptor(
            "jaypay_ledger_clearing_oldest_item_age_seconds",
            "Age of the oldest open item of the clearing account at the last reconciliation, 0 when none is open",
            None,
            MetricType::Gauge,
        )?;
        for (account, clearing) in [
            (
                "DIRECT_TOP_UP_CLEARING",
                &reconciliation.direct_top_up_clearing,
            ),
            (
                "BANK_TRANSFER_CLEARING",
                &reconciliation.bank_transfer_clearing,
            ),
        ] {
            ConstGauge::new(oldest_item_age_seconds(clearing))
                .encode(ages.encode_family(&[("account", account)])?)?;
        }
        let millis = at
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis());
        gauge(
            &mut encoder,
            "jaypay_ledger_reconciled_timestamp_seconds",
            "Time of the last reconciliation of the ledger that succeeded",
            millis as f64 / 1000.0,
        )
    }
}
