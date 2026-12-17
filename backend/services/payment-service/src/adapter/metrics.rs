use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, Mutex},
};

use jaypay_common::metrics::Metrics;
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{MetricType, counter::ConstCounter, gauge::ConstGauge},
};

use crate::{
    application::SettlementRun,
    domain::{LedgerUnread, PayoutsToHandle, ReconciliationGauges, UnpaidOfReason},
};

pub const SETTLEMENT_RUNS: &str = "jaypay_settlement_runs";
pub const SETTLEMENT_RUNS_HELP: &str = "Settlement runs since the start, by how each ended: PAID_OUT it reached every payable payment, ACCOUNTS_UNANSWERED it did but banking-service did not answer about the account of a merchant whose payments wait, or the lookups it did not get an answer to took their time and it did not ask, NOTHING_TO_PAY, PAYOUTS_STOPPED a payout stop is in force, LEDGER_NOT_RECONCILED it stopped the payouts, LEDGER_UNREAD and MERCHANT_LEDGERS_UNREAD money-service did not answer the reconciliation or the ledger of each merchant so it paid nothing, STORE_FAILED the payment store failed and the run ended there";

#[derive(Clone, Debug, Default)]
pub struct SettlementRuns(Arc<Mutex<BTreeMap<SettlementRun, u64>>>);

impl SettlementRuns {
    pub fn new(metrics: &Metrics) -> Self {
        let runs = Self::default();
        metrics.collect(runs.clone());
        runs
    }

    pub fn count(&self, run: SettlementRun) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(run)
            .or_default() += 1;
    }
}

impl Collector for SettlementRuns {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let runs = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if runs.is_empty() {
            return Ok(());
        }
        let mut family = encoder.encode_descriptor(
            SETTLEMENT_RUNS,
            SETTLEMENT_RUNS_HELP,
            None,
            MetricType::Counter,
        )?;
        for (run, count) in runs.iter() {
            ConstCounter::new(*count)
                .encode(family.encode_family(&[("outcome", run.as_str())])?)?;
        }
        Ok(())
    }
}

pub const LEDGER_GATE_UNREAD: &str = "jaypay_ledger_gate_unread";
pub const LEDGER_GATE_UNREAD_HELP: &str = "Reads of the reconciliation of the ledger that gave payment-service no evidence since the start, so no payout moved and no stop was lifted on them, by reason: unread money-service did not answer in time or answered an error, busy it answered 429 RECONCILIATION_BUSY, not_strict a lift asked for a strict read and the answer was not one, invalid_contract a field of the answer is missing, unknown or contradicts another";

#[derive(Clone, Debug, Default)]
pub struct LedgerGateUnread(Arc<Mutex<BTreeMap<LedgerUnread, u64>>>);

impl LedgerGateUnread {
    pub fn new(metrics: &Metrics) -> Self {
        let unread = Self::default();
        metrics.collect(unread.clone());
        unread
    }

    pub fn count(&self, reason: LedgerUnread) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(reason)
            .or_default() += 1;
    }
}

impl Collector for LedgerGateUnread {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let unread = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if unread.is_empty() {
            return Ok(());
        }
        let mut family = encoder.encode_descriptor(
            LEDGER_GATE_UNREAD,
            LEDGER_GATE_UNREAD_HELP,
            None,
            MetricType::Counter,
        )?;
        for (reason, count) in unread.iter() {
            ConstCounter::new(*count)
                .encode(family.encode_family(&[("reason", reason.as_str())])?)?;
        }
        Ok(())
    }
}

pub const UNPAID_PAYMENTS: &str = "jaypay_settlement_unpaid_payments";
pub const UNPAID_PAYMENTS_HELP: &str =
    "Paid payments that no settlement run has paid out, by the reason they wait, at the last read";
pub const OLDEST_UNPAID_PAYMENT_AGE: &str = "jaypay_settlement_oldest_unpaid_payment_age_seconds";
pub const OLDEST_UNPAID_PAYMENT_AGE_HELP: &str = "Seconds since the oldest paid payment that no settlement run has paid out was paid, by the reason it waits, 0 when none waits";

pub const PAYOUTS_TO_HANDLE: &str = "jaypay_settlement_payouts_to_handle";
pub const PAYOUTS_TO_HANDLE_HELP: &str = "Payouts a person has to look at, by situation: CLOSED_BUT_PAID a person closed it as not paid without the bank and the bank paid it later and nobody acknowledged it, PROCESSING_OVERDUE the bank has processed longer than PAYOUT_PROCESSING_ALERT_SECONDS, NEEDS_REVIEW nobody could ask the bank for longer than PAYOUT_UNANSWERED_REVIEW_SECONDS, PAID_DESPITE_REFUSAL the bank refused although the money moved and nobody acknowledged it";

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

pub const PUBLIC_IDS_MISSING: &str = "jaypay_payment_public_ids_missing";
pub const PUBLIC_IDS_MISSING_HELP: &str = "Rows without a public id, by table, counted each time the fill reaches the key that was last when its pass started";

#[derive(Clone, Debug, Default)]
pub struct PublicIdGauges(Arc<Mutex<Vec<(&'static str, i64)>>>);

impl PublicIdGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub fn report(&self, table: &'static str, missing: i64) {
        let mut counted = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match counted.iter_mut().find(|(of, _)| *of == table) {
            Some((_, rows)) => *rows = missing,
            None => counted.push((table, missing)),
        }
    }
}

impl Collector for PublicIdGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let counted = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if counted.is_empty() {
            return Ok(());
        }
        let mut missing = encoder.encode_descriptor(
            PUBLIC_IDS_MISSING,
            PUBLIC_IDS_MISSING_HELP,
            None,
            MetricType::Gauge,
        )?;
        for (table, rows) in counted.iter() {
            ConstGauge::new(*rows).encode(missing.encode_family(&[("table", *table)])?)?;
        }
        Ok(())
    }
}
