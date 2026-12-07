use std::{
    fmt,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use durably_deadline::Overdue;
use durably_outbox::{Panics, Waiting};

use jaypay_common::metrics::Metrics;
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{MetricType, counter::ConstCounter, gauge::ConstGauge},
};

use sqlx::PgPool;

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
            ("RECHARGE_SUSPENSE", &reconciliation.recharge_suspense),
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

#[derive(Clone, Debug, Default)]
pub struct BankBalanceGauges(Arc<Mutex<Option<(i64, i64)>>>);

impl BankBalanceGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub fn counted(&self, unresolved: i64, not_compared: i64) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((unresolved, not_compared));
    }
}

impl Collector for BankBalanceGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let latest = *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some((unresolved, not_compared)) = latest else {
            return Ok(());
        };
        gauge(
            &mut encoder,
            "jaypay_bank_balance_differences_unresolved",
            "Differences between the BANK account of the ledger and the balance of the bank statement that are not resolved",
            unresolved as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_bank_balance_days_not_compared",
            "Days whose bank balance is due and not yet compared with the ledger, because the statement is not reconciled or banking-service did not answer",
            not_compared as f64,
        )
    }
}

#[derive(Clone, Copy, Debug)]
struct GaveUp {
    rollbacks_unconfirmed: i64,
    needing_review: i64,
    outbox: Waiting,
    deadlines: Overdue,
}

#[derive(Clone, Debug, Default)]
pub struct GaveUpGauges(Arc<Mutex<Option<GaveUp>>>);

impl GaveUpGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub async fn read(&self, pool: &PgPool) -> Result<(), sqlx::Error> {
        let rollbacks_unconfirmed = sqlx::query_scalar(
            "SELECT count(*) FROM wallet_change WHERE status = 'ROLLBACK_UNCONFIRMED'",
        )
        .fetch_one(pool)
        .await?;
        let needing_review = sqlx::query_scalar(
            "SELECT count(*) FROM wallet_change \
             WHERE status = 'ROLLBACK_UNCONFIRMED' AND review_needed_at IS NOT NULL",
        )
        .fetch_one(pool)
        .await?;
        let found = GaveUp {
            rollbacks_unconfirmed,
            needing_review,
            outbox: durably_outbox::waiting(pool).await?,
            deadlines: durably_deadline::overdue(pool).await?,
        };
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

impl Collector for GaveUpGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let Some(found) = *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        else {
            return Ok(());
        };
        gauge(
            &mut encoder,
            "jaypay_recharge_rollbacks_unconfirmed",
            "Top-ups whose rollback the bank never confirmed, so nobody knows whether the charge was refunded",
            found.rollbacks_unconfirmed as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_recharges_needing_review",
            "Top-ups whose rollback is still unconfirmed after the bank was asked for the last time, so a person has to settle them",
            found.needing_review as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_outbox_messages",
            "Messages in durably_outbox that are not sent yet",
            found.outbox.messages as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_outbox_oldest_message_age_seconds",
            "Time since the oldest message in durably_outbox was published, 0 when it is empty",
            seconds(found.outbox.oldest),
        )?;
        gauge(
            &mut encoder,
            "jaypay_deadlines_failed",
            "Deadlines in durably_deadline that used all their attempts and never run again",
            found.deadlines.failed as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_deadline_oldest_overdue_seconds",
            "Time since the oldest deadline that can still run was first due, which a retry does not reset, 0 when none was due yet",
            seconds(found.deadlines.oldest),
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct WorkerPanics(Arc<Mutex<Vec<(&'static str, Panics)>>>);

impl WorkerPanics {
    pub fn new(metrics: &Metrics) -> Self {
        let panics = Self::default();
        metrics.collect(panics.clone());
        panics
    }

    pub fn watch(&self, worker: &'static str, panics: Panics) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((worker, panics));
    }
}

impl Collector for WorkerPanics {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let watched = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut workers: Vec<(&str, u64)> = Vec::new();
        for (worker, panics) in watched.iter() {
            match workers.iter_mut().find(|(name, _)| name == worker) {
                Some((_, count)) => *count += panics.count(),
                None => workers.push((worker, panics.count())),
            }
        }
        if workers.is_empty() {
            return Ok(());
        }
        let mut family = encoder.encode_descriptor(
            "jaypay_worker_panics",
            "Panics a background worker of this process outlived since the process started",
            None,
            MetricType::Counter,
        )?;
        for (worker, count) in workers {
            ConstCounter::new(count).encode(family.encode_family(&[("worker", worker)])?)?;
        }
        Ok(())
    }
}
