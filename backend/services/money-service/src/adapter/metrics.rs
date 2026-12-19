use std::{
    collections::BTreeMap,
    fmt,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use outlast::projection::{Part, status};

use jaypay_common::{metrics::Metrics, outlast_gauges::OutlastGauges};
use jaypay_top_up_review::{Entered, RefundObserved, RefundSafety, refund_safety};
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{
        MetricType,
        counter::ConstCounter,
        gauge::ConstGauge,
        histogram::{Histogram, exponential_buckets},
    },
};

use sqlx::PgPool;

use crate::{
    adapter::{
        adjustment_requests,
        notices::{NOTICES, WORKERS_OF_THE_NOTICES},
        payout_control::{self, ControlCounted},
        persistence::legacy_top_up_work,
        revision::RevisionCounts,
    },
    application::{Freshness, ReadRefused, TopUpDrain},
    domain::{
        Clearing, ControlResult, Finding, Reconciliation, RunOutcome, RunReason, SumsState,
        checkpoint::{Eligibility, ShadowEvidence},
        repair::RepairState,
    },
};

type Latest = Arc<Mutex<Option<(Reconciliation, SystemTime)>>>;

#[derive(Clone, Debug, Default)]
pub struct LedgerGauges(Latest);

impl LedgerGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub fn reconciled(&self, reconciliation: Reconciliation, at: SystemTime) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((reconciliation, at));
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

fn revision_gauges(
    encoder: &mut DescriptorEncoder,
    revisions: &RevisionCounts,
) -> Result<(), fmt::Error> {
    for (name, help, value) in [
        (
            "jaypay_bank_balance_days_not_revisable",
            "Days observed in the last 35 days whose completed comparison of the bank balance has no watermark or no trusted generation, so no late entry can revise them",
            revisions.days_not_revisable as f64,
        ),
        (
            "jaypay_bank_balance_originals_not_checked",
            "Completed days of the bank balance of the current generation that can be revised and whose late entries were not yet looked for",
            revisions.originals_not_checked as f64,
        ),
        (
            "jaypay_bank_balance_coverage_abandoned",
            "Generations of the checkpoint of the bank balance left behind by a restore or a promotion, whose late entries nobody looked for after the last check",
            revisions.coverage_abandoned as f64,
        ),
        (
            "jaypay_bank_balance_revision_work_isolated",
            "Open revisions and days without a check of late entries of another generation or another algorithm than the current one, which are not run",
            revisions.work_isolated as f64,
        ),
        (
            "jaypay_bank_balance_revision_days_owed",
            "Completed days of the bank balance still in the range of an open revision",
            revisions.days_owed as f64,
        ),
        (
            "jaypay_bank_balance_revision_work_open",
            "Revisions of the bank balance found and not yet run to the end of their range",
            revisions.works_open as f64,
        ),
        (
            "jaypay_bank_balance_revision_work_oldest_seconds",
            "Seconds since the oldest open revision of the bank balance was found, 0 while none is open",
            revisions.work_oldest_seconds,
        ),
        (
            "jaypay_bank_balance_revisions_of_resolved_days",
            "Revisions of days of the bank balance whose difference a person resolved, where the later of the revision and the resolution happened in the last 24 hours",
            revisions.revisions_of_resolved_days as f64,
        ),
    ] {
        gauge(encoder, name, help, value)?;
    }
    Ok(())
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
        gauge(
            &mut encoder,
            "jaypay_ledger_mismatched_account_balances",
            "Accounts with a balance row whose booked amount differs from the sum of their lines in the ledger",
            reconciliation.mismatched_account_balance_count as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_ledger_mismatched_reserved",
            "Wallets that reserve another amount than their open holds set aside",
            reconciliation.mismatched_reserved_count as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_ledger_paid_ahead_of_bank",
            "Won refunded to members before the bank answered their transfer, open to claim from the bank or to recover",
            reconciliation.paid_ahead_of_bank as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_ledger_bank_claims_difference",
            "The account of money paid ahead of the bank less the open claims on the bank, 0 when every claim has its row",
            reconciliation.bank_claims_difference as f64,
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
            "End of the latest reconciliation of the ledger that any instance completed, as the database keeps it",
            millis as f64 / 1000.0,
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BankBalanceCounts {
    pub unresolved: i64,
    pub not_compared: i64,
    pub last_compared_seconds: f64,
    pub superseded: bool,
    pub sums: Option<SumsState>,
    pub sums_not_verified_seconds: f64,
    pub checkpoint: Option<CheckpointCounts>,
    pub revisions: Option<RevisionCounts>,
}

#[derive(Clone, Copy, Debug)]
pub struct CheckpointCounts {
    pub eligibility: Option<Eligibility>,
    pub days_by_evidence: [(ShadowEvidence, i64); 4],
    pub days_failed: i64,
    pub integrity_findings: i64,
    pub lines_unseen: i64,
    pub facts: [(&'static str, bool); 5],
    pub repair_state: Option<RepairState>,
    pub repair_without_progress_seconds: f64,
    pub candidate_seconds: f64,
    pub verification_owed_seconds: f64,
    pub recount_work_open: i64,
    pub recount_work_oldest_seconds: f64,
}

#[derive(Debug, Default)]
struct BankBalanceSeen {
    counts: Mutex<Option<(BankBalanceCounts, Instant)>>,
    comparison_enabled: Mutex<Option<bool>>,
    checkpoint_verifications_not_recorded: AtomicU64,
    revision_batches_failed: AtomicU64,
}

#[derive(Clone, Debug, Default)]
pub struct BankBalanceGauges(Arc<BankBalanceSeen>);

impl BankBalanceGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub fn counted(&self, counts: BankBalanceCounts) {
        *self
            .0
            .counts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((counts, Instant::now()));
    }

    pub fn comparison_enabled(&self, enabled: bool) {
        *self
            .0
            .comparison_enabled
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(enabled);
    }

    pub fn a_revision_batch_failed(&self) {
        self.0
            .revision_batches_failed
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn a_checkpoint_verification_not_recorded(&self) {
        self.0
            .checkpoint_verifications_not_recorded
            .fetch_add(1, Ordering::Relaxed);
    }
}

impl Collector for BankBalanceGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let enabled = *self
            .0
            .comparison_enabled
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(enabled) = enabled {
            gauge(
                &mut encoder,
                "jaypay_bank_balance_comparison_enabled",
                "1 when this instance runs the comparison of the bank balance and the verification of its sums, 0 when BANK_BALANCE_COMPARISON turned them off",
                f64::from(u8::from(enabled)),
            )?;
        }
        ConstCounter::new(
            self.0
                .checkpoint_verifications_not_recorded
                .load(Ordering::Relaxed),
        )
        .encode(encoder.encode_descriptor(
            "jaypay_bank_balance_checkpoint_verifications_not_recorded",
            "Verifications of the checkpoint of the bank balance that wrote nothing because a comparison held its lock for too long; each runs again at the next look",
            None,
            MetricType::Counter,
        )?)?;
        ConstCounter::new(self.0.revision_batches_failed.load(Ordering::Relaxed)).encode(
            encoder.encode_descriptor(
                "jaypay_bank_balance_revision_batches_failed",
                "Batches of the revision of the bank balance, of checks of late entries or of days revised, that failed and wrote nothing; each runs again at the next look",
                None,
                MetricType::Counter,
            )?,
        )?;
        let latest = *self
            .0
            .counts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some((counts, counted_at)) = latest else {
            return Ok(());
        };
        gauge(
            &mut encoder,
            "jaypay_bank_balance_differences_unresolved",
            "Differences between the BANK account of the ledger and the balance of the bank statement that are not resolved",
            counts.unresolved as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_bank_balance_days_not_compared",
            "Days whose bank balance is due and not yet compared with the ledger, because the statement is not reconciled or banking-service did not answer",
            counts.not_compared as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_bank_balance_last_compared_seconds",
            "Seconds since the cut-off of the last day whose bank balance was compared, since the first attempt of the oldest day not compared while none was, and since the last count while no day was tried, growing from the last count to each scrape",
            counts.last_compared_seconds + counted_at.elapsed().as_secs_f64(),
        )?;
        gauge(
            &mut encoder,
            "jaypay_bank_balance_superseded",
            "1 when a newer release activated the checkpoint of the bank balance, so this instance writes nothing to the comparison of the bank balance",
            f64::from(u8::from(counts.superseded)),
        )?;
        gauge(
            &mut encoder,
            "jaypay_bank_balance_sums_not_verified_seconds",
            "Seconds since the whole ledger summed again last gave the sums the comparison of the bank balance keeps, counted from the first kept sums while none was verified, 0 while no sums are kept",
            counts.sums_not_verified_seconds,
        )?;
        let mut states = encoder.encode_descriptor(
            "jaypay_bank_balance_sums_state",
            "1 for the state of the sums the next comparison of the bank balance adds to, by state, and 0 for every state while no sums are kept",
            None,
            MetricType::Gauge,
        )?;
        for state in SumsState::ALL {
            let value = f64::from(u8::from(counts.sums == Some(state)));
            ConstGauge::new(value).encode(states.encode_family(&[("state", state.name())])?)?;
        }
        if let Some(revisions) = counts.revisions {
            revision_gauges(&mut encoder, &revisions)?;
        }
        let Some(checkpoint) = counts.checkpoint else {
            return Ok(());
        };
        let mut eligibility = encoder.encode_descriptor(
            "jaypay_bank_balance_checkpoint_eligibility",
            "1 for the eligibility of the checkpoint of the bank balance, by eligibility, and 0 for every other one",
            None,
            MetricType::Gauge,
        )?;
        for state in Eligibility::ALL {
            let value = f64::from(u8::from(checkpoint.eligibility == Some(state)));
            ConstGauge::new(value)
                .encode(eligibility.encode_family(&[("eligibility", state.name())])?)?;
        }
        let mut evidence = encoder.encode_descriptor(
            "jaypay_bank_balance_shadow_days",
            "Days observed in the last 35 days whose latest comparison of the bank balance gave this evidence about the checkpoint against the whole ledger read in the same snapshot",
            None,
            MetricType::Gauge,
        )?;
        for (kind, days) in checkpoint.days_by_evidence {
            ConstGauge::new(days as f64)
                .encode(evidence.encode_family(&[("evidence", kind.name())])?)?;
        }
        gauge(
            &mut encoder,
            "jaypay_bank_balance_shadow_failed_days",
            "Days observed in the last 35 days whose latest comparison of the bank balance could not read or write the checkpoint and was compared by the kept sums alone, or that a comparison finished without an observation",
            checkpoint.days_failed as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_bank_balance_integrity_findings",
            "Lines of the ledger found with a transaction id other than the one of their entry, each added to an entry after it was posted, that no closing event of a person settled",
            checkpoint.integrity_findings as f64,
        )?;
        checkpoint_repair_gauges(&mut encoder, &checkpoint)
    }
}

#[derive(Clone, Copy, Debug)]
struct GaveUp {
    rollbacks_unconfirmed: i64,
    needing_review: i64,
    evidence_conflicts: i64,
    set_aside: i64,
    notices: NoticesBehind,
    holds_past_their_time: i64,
    oldest_hold_past_its_time: f64,
    entries_not_posted: i64,
    obligations_unproven: i64,
    refund_lines_asked_otherwise: i64,
    refund_lines_unproven: i64,
    legacy_work: TopUpDrain,
    legacy_retired: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct NoticesBehind {
    events: u64,
    oldest: Option<Duration>,
    parts_stopped: u64,
}

async fn notices_behind(pool: &PgPool) -> Result<NoticesBehind, sqlx::Error> {
    let mut behind = NoticesBehind::default();
    for part in Part::every(WORKERS_OF_THE_NOTICES.len() as u32) {
        let Some(status) = status(pool, &part.name_of(NOTICES)).await? else {
            continue;
        };
        behind.events = behind.events.max(status.lag_events);
        behind.oldest = behind.oldest.max(status.lag);
        behind.parts_stopped += u64::from(status.failed_event.is_some());
    }
    Ok(behind)
}

fn evidence_conflicts(asked: Vec<(String, String, String, Option<String>)>) -> i64 {
    let mut of_each: BTreeMap<String, (Entered, Vec<RefundObserved>)> = BTreeMap::new();
    for (request_id, status, outcome, observed) in asked {
        let entered = match status.as_str() {
            "CHARGE_REFUSED_BUT_MOVED" => Entered::ChargeRefusedButMoved,
            _ => Entered::RefundUnconfirmed,
        };
        of_each
            .entry(request_id)
            .or_insert_with(|| (entered, Vec::new()))
            .1
            .push(match observed {
                Some(observed) => RefundObserved::kept(&observed),
                None => RefundObserved::kept_by_money_service_without_evidence(&outcome),
            });
    }
    of_each
        .into_values()
        .filter(|(entered, observed)| {
            refund_safety(*entered, observed.iter().copied()) == RefundSafety::Conflict
        })
        .count() as i64
}

#[derive(Clone, Debug)]
pub struct GaveUpGauges {
    found: Arc<Mutex<Option<GaveUp>>>,
    outlast: OutlastGauges,
}

impl GaveUpGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self {
            found: Arc::default(),
            outlast: OutlastGauges::new(metrics),
        };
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
             WHERE status IN ('ROLLBACK_UNCONFIRMED', 'CHARGE_REFUSED_BUT_MOVED') \
             AND review_needed_at IS NOT NULL \
             AND NOT EXISTS (SELECT 1 FROM ledger_top_up_opened opened \
             WHERE opened.request_id = wallet_change.request_id)",
        )
        .fetch_one(pool)
        .await?;
        let asked: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
            "SELECT change.request_id, change.status, action.outcome, action.observed \
             FROM wallet_change change JOIN review_action action \
             ON action.request_id = change.request_id AND action.action = 'ASK_AGAIN' \
             WHERE change.status IN ('ROLLBACK_UNCONFIRMED', 'CHARGE_REFUSED_BUT_MOVED') \
             AND change.review_needed_at IS NOT NULL \
             AND NOT EXISTS (SELECT 1 FROM ledger_top_up_opened opened \
             WHERE opened.request_id = change.request_id) \
             ORDER BY change.request_id, action.action_id",
        )
        .fetch_all(pool)
        .await?;
        let evidence_conflicts = evidence_conflicts(asked);
        let set_aside = sqlx::query_scalar(
            "SELECT count(*) FROM wallet_recharged_set_aside WHERE sent_again_at IS NULL",
        )
        .fetch_one(pool)
        .await?;
        let (holds_past_their_time, oldest_hold_past_its_time) = sqlx::query_as(
            "SELECT count(*), \
             coalesce(extract(epoch FROM now() - min(expires_at)), 0)::float8 \
             FROM ledger_hold WHERE status = 'OPEN' AND expires_at <= now()",
        )
        .fetch_one(pool)
        .await?;
        let entries_not_posted =
            sqlx::query_scalar("SELECT count(*) FROM entry_not_posted WHERE closed_at IS NULL")
                .fetch_one(pool)
                .await?;
        let obligations_unproven =
            sqlx::query_scalar("SELECT count(*) FROM payout_obligation_unproven")
                .fetch_one(pool)
                .await?;
        let refund_lines_asked_otherwise = sqlx::query_scalar(
            "SELECT count(*) FROM payment_refund WHERE asked_after_payout <> after_payout",
        )
        .fetch_one(pool)
        .await?;
        let (legacy_work, legacy_retired) = legacy_top_up_work(pool).await?;
        let refund_lines_unproven = sqlx::query_scalar("SELECT count(*) FROM refund_line_unproven")
            .fetch_one(pool)
            .await?;
        let found = GaveUp {
            refund_lines_unproven,
            refund_lines_asked_otherwise,
            legacy_work,
            legacy_retired,
            entries_not_posted,
            obligations_unproven,
            holds_past_their_time,
            oldest_hold_past_its_time,
            rollbacks_unconfirmed,
            needing_review,
            evidence_conflicts,
            set_aside,
            notices: notices_behind(pool).await?,
        };
        self.outlast.read(pool).await?;
        *self
            .found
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
            .found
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
            "jaypay_recharge_refund_evidence_conflicts",
            "Top-ups in review about whose refund the bank gave answers that cannot both be true, so every route is closed until a person reads the evidence",
            found.evidence_conflicts as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_wallet_recharged_set_aside",
            "Notices of a credited top-up that a person set aside and that were not sent again, so the other services do not know of the top-up",
            found.set_aside as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_recharge_notice_events_behind",
            "Wallet events that the part of the recharge notices that is furthest behind has not read yet",
            found.notices.events as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_recharge_notice_oldest_event_age_seconds",
            "Age of the oldest wallet event that a part of the recharge notices has not read yet, 0 when every part has read every event",
            seconds(found.notices.oldest),
        )?;
        gauge(
            &mut encoder,
            "jaypay_recharge_notice_parts_stopped",
            "Parts of the recharge notices whose last read failed, so the notices of their members wait",
            found.notices.parts_stopped as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_holds_past_their_time",
            "Open holds past their time that no round has expired yet, whose money stays reserved",
            found.holds_past_their_time as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_hold_oldest_past_its_time_seconds",
            "Time since the oldest open hold passed its time, 0 when no open hold is past its time",
            found.oldest_hold_past_its_time,
        )?;
        gauge(
            &mut encoder,
            "jaypay_entries_not_posted",
            "Entries the code built that cannot be posted and that no staff member closed, each a defect of the service",
            found.entries_not_posted as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_payout_obligations_unproven",
            "Payouts recorded before the obligations that the ledger does not prove to be the one payout of a payment, each kept with a reason",
            found.obligations_unproven as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_refund_lines_unproven",
            "Refunds of a payment that are not recorded, because the ledger does not prove on which side of the payout they are, each kept with a reason",
            found.refund_lines_unproven as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_refund_lines_asked_otherwise",
            "Refunds of a payment that were asked as before or after the payout and that the ledger recorded the other way, by what it holds",
            found.refund_lines_asked_otherwise as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_legacy_top_ups_retired",
            "1 once the old top-ups of money-service were retired, 0 before",
            f64::from(u8::from(found.legacy_retired)),
        )?;
        let mut work = encoder.encode_descriptor(
            "jaypay_legacy_top_up_work",
            "Work left of the old top-ups of money-service, by what it is, as the drain of GET /money/top-up-retirement counts it",
            None,
            MetricType::Gauge,
        )?;
        for (what, left) in found.legacy_work.by_name() {
            ConstGauge::new(left as f64).encode(work.encode_family(&[("what", what)])?)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RunsState {
    pub scheduled_at: Option<f64>,
    pub on_demand_at: Option<f64>,
    pub unverified_seconds: Option<f64>,
    pub slots_missed: i64,
    pub running: i64,
}

type Ends = BTreeMap<(&'static str, &'static str, &'static str), u64>;

#[derive(Debug, Default)]
struct Runs {
    ends: Ends,
    fenced: u64,
    state: Option<RunsState>,
    found: Vec<(&'static str, String, i64)>,
    asked: BTreeMap<(&'static str, &'static str), u64>,
    not_kept: BTreeMap<&'static str, u64>,
    lifts: BTreeMap<&'static str, u64>,
    control: Option<ControlCounted>,
    adjustment_requests_inconsistent: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct ReconciliationMetrics {
    runs: Arc<Mutex<Runs>>,
    scheduled: Histogram,
    on_demand: Histogram,
}

impl Default for ReconciliationMetrics {
    fn default() -> Self {
        Self {
            runs: Arc::default(),
            scheduled: Histogram::new(exponential_buckets(0.01, 2.0, 14)),
            on_demand: Histogram::new(exponential_buckets(0.01, 2.0, 14)),
        }
    }
}

impl ReconciliationMetrics {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    fn runs(&self) -> std::sync::MutexGuard<'_, Runs> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn ended(
        &self,
        reason: RunReason,
        outcome: RunOutcome,
        result: ControlResult,
        took: Duration,
    ) {
        *self
            .runs()
            .ends
            .entry((reason.name(), outcome.name(), result.name()))
            .or_default() += 1;
        match reason {
            RunReason::Scheduled => self.scheduled.observe(took.as_secs_f64()),
            RunReason::OnDemand => self.on_demand.observe(took.as_secs_f64()),
        }
    }

    pub fn abandoned(&self, reason: RunReason) {
        *self
            .runs()
            .ends
            .entry((
                reason.name(),
                RunOutcome::Abandoned.name(),
                ControlResult::Incomplete.name(),
            ))
            .or_default() += 1;
    }

    pub fn fenced(&self) {
        self.runs().fenced += 1;
    }

    pub fn asked(&self, freshness: Freshness, refused: Option<ReadRefused>) {
        let answer = match refused {
            None => "served",
            Some(ReadRefused::Overloaded(_)) => "busy",
            Some(ReadRefused::TimedOut) => "timed_out",
            Some(ReadRefused::Busy | ReadRefused::Failed) => "failed",
        };
        *self
            .runs()
            .asked
            .entry((freshness.name(), answer))
            .or_default() += 1;
    }

    pub fn counted(&self, state: RunsState) {
        self.runs().state = Some(state);
    }

    pub fn not_kept(&self, step: &'static str) {
        *self.runs().not_kept.entry(step).or_default() += 1;
    }

    pub fn lift_answered(&self, outcome: &'static str) {
        *self.runs().lifts.entry(outcome).or_default() += 1;
    }

    pub fn control_counted(&self, control: Option<ControlCounted>) {
        self.runs().control = control;
    }

    pub fn adjustment_requests_counted(&self, inconsistent: i64) {
        self.runs().adjustment_requests_inconsistent = Some(inconsistent);
    }

    pub fn found(&self, findings: &[Finding]) {
        self.runs().found = findings
            .iter()
            .map(|finding| {
                (
                    finding.invariant.name(),
                    finding.currency.clone(),
                    finding.counted,
                )
            })
            .collect();
    }
}

impl Collector for ReconciliationMetrics {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let runs = self.runs();
        let mut ends = encoder.encode_descriptor(
            "jaypay_ledger_reconciliation_runs",
            "Reconciliations of the ledger this instance ended, by reason, outcome and control result",
            None,
            MetricType::Counter,
        )?;
        for ((reason, outcome, result), count) in &runs.ends {
            ConstCounter::new(*count).encode(ends.encode_family(&[
                ("reason", *reason),
                ("outcome", *outcome),
                ("result", *result),
            ])?)?;
        }
        let mut asked = encoder.encode_descriptor(
            "jaypay_ledger_reconciliation_asked",
            "Reconciliations of the ledger asked of this instance, by the freshness asked for and how they were answered",
            None,
            MetricType::Counter,
        )?;
        for ((freshness, answer), count) in &runs.asked {
            ConstCounter::new(*count)
                .encode(asked.encode_family(&[("freshness", *freshness), ("answer", *answer)])?)?;
        }
        ConstCounter::new(runs.fenced).encode(encoder.encode_descriptor(
            "jaypay_ledger_reconciliation_fenced",
            "Reads of the ledger this instance ended after their run was already marked abandoned, whose result was not kept",
            None,
            MetricType::Counter,
        )?)?;
        let mut not_kept = encoder.encode_descriptor(
            "jaypay_ledger_reconciliation_not_kept",
            "Ends of a reconciliation of the ledger this instance could not commit, by the step that failed, so the run waits for the sweep",
            None,
            MetricType::Counter,
        )?;
        for (step, count) in &runs.not_kept {
            ConstCounter::new(*count).encode(not_kept.encode_family(&[("step", *step)])?)?;
        }
        let mut lifts = encoder.encode_descriptor(
            "jaypay_payout_ledger_lifts",
            "Lifts of a block of the ledger for which this instance read the ledger, by their answer",
            None,
            MetricType::Counter,
        )?;
        for (outcome, count) in &runs.lifts {
            ConstCounter::new(*count).encode(lifts.encode_family(&[("outcome", *outcome)])?)?;
        }
        payout_control::GATES.encode(&mut encoder)?;
        adjustment_requests::encode_refused(&mut encoder)?;
        if let Some(inconsistent) = runs.adjustment_requests_inconsistent {
            gauge(
                &mut encoder,
                "jaypay_adjustment_requests_inconsistent",
                "Adjustment requests whose request row, approval and adjustment do not agree, 0 when every request agrees",
                inconsistent as f64,
            )?;
        }
        if let Some(control) = &runs.control {
            gauge(
                &mut encoder,
                "jaypay_payout_control_enforced",
                "1 once the control of the payouts refuses a new payout entry for a block, a run past its deadline or evidence too old, 0 while it only records",
                f64::from(u8::from(control.enforced)),
            )?;
            let mut open = encoder.encode_descriptor(
                "jaypay_payout_blocks_open",
                "Open blocks of the payouts, by cause",
                None,
                MetricType::Gauge,
            )?;
            for (cause, count, _) in &control.blocks {
                ConstGauge::new(*count)
                    .encode(open.encode_family(&[("cause", cause.as_str())])?)?;
            }
            let mut oldest = encoder.encode_descriptor(
                "jaypay_payout_block_oldest_age_seconds",
                "Seconds since the oldest open block of the payouts was opened, by cause, absent for a cause with none open",
                None,
                MetricType::Gauge,
            )?;
            for (cause, _, age) in &control.blocks {
                ConstGauge::new(*age)
                    .encode(oldest.encode_family(&[("cause", cause.as_str())])?)?;
            }
            if let Some(age) = control.evidence_age_seconds {
                gauge(
                    &mut encoder,
                    "jaypay_payout_evidence_age_seconds",
                    "Seconds since the read of the latest completed reconciliation of the ledger that saw this incarnation of the control with the algorithm it accepts, absent while there is none",
                    age,
                )?;
            }
            gauge(
                &mut encoder,
                "jaypay_payout_runs_past_their_deadline",
                "Scheduled reconciliations of the ledger still running past their deadline, each of which closes the gate of the payouts once it is enforced",
                control.runs_past_their_deadline as f64,
            )?;
        }
        let mut durations = encoder.encode_descriptor(
            "jaypay_ledger_reconciliation_duration_seconds",
            "Time from the start of a reconciliation of the ledger to its end on this instance, by reason",
            None,
            MetricType::Histogram,
        )?;
        self.scheduled
            .encode(durations.encode_family(&[("reason", RunReason::Scheduled.name())])?)?;
        self.on_demand
            .encode(durations.encode_family(&[("reason", RunReason::OnDemand.name())])?)?;
        let mut found = encoder.encode_descriptor(
            "jaypay_ledger_reconciliation_findings",
            "What the latest completed reconciliation of the ledger of any instance found, by invariant and currency, absent for what it did not find",
            None,
            MetricType::Gauge,
        )?;
        for (invariant, currency, counted) in &runs.found {
            ConstGauge::new(*counted).encode(
                found
                    .encode_family(&[("invariant", *invariant), ("currency", currency.as_str())])?,
            )?;
        }
        let Some(state) = runs.state else {
            return Ok(());
        };
        let mut successes = encoder.encode_descriptor(
            "jaypay_ledger_reconciliation_last_success_timestamp_seconds",
            "End of the latest completed reconciliation of the ledger of any instance, by reason, absent while none completed",
            None,
            MetricType::Gauge,
        )?;
        for (reason, at) in [
            (RunReason::Scheduled, state.scheduled_at),
            (RunReason::OnDemand, state.on_demand_at),
        ] {
            if let Some(at) = at {
                ConstGauge::new(at)
                    .encode(successes.encode_family(&[("reason", reason.name())])?)?;
            }
        }
        gauge(
            &mut encoder,
            "jaypay_ledger_reconciliation_unverified_age_seconds",
            "Seconds since the read of the latest reconciliation of the ledger that passed, counted from the first run while none passed, 0 while none ran",
            state.unverified_seconds.unwrap_or_default(),
        )?;
        gauge(
            &mut encoder,
            "jaypay_ledger_reconciliation_slots_missed",
            "Scheduled slots of the last hour, since the first scheduled run, that no instance claimed",
            state.slots_missed as f64,
        )?;
        gauge(
            &mut encoder,
            "jaypay_ledger_reconciliation_running",
            "Reconciliations of the ledger the database holds as running",
            state.running as f64,
        )
    }
}

fn checkpoint_repair_gauges(
    encoder: &mut DescriptorEncoder,
    checkpoint: &CheckpointCounts,
) -> Result<(), fmt::Error> {
    gauge(
        encoder,
        "jaypay_bank_balance_lines_unseen",
        "Lines of the ledger with a transaction id other than the one of their entry that the last finished scan saw without a finding row",
        checkpoint.lines_unseen as f64,
    )?;
    let mut facts = encoder.encode_descriptor(
        "jaypay_bank_balance_checkpoint_fact",
        "1 when this fact of the state of the checkpoint of the bank balance holds, by fact, and 0 when it does not",
        None,
        MetricType::Gauge,
    )?;
    for (fact, holds) in checkpoint.facts {
        ConstGauge::new(f64::from(u8::from(holds)))
            .encode(facts.encode_family(&[("fact", fact)])?)?;
    }
    let mut repair = encoder.encode_descriptor(
        "jaypay_bank_balance_checkpoint_repair_state",
        "1 for the state of the open repair of the checkpoint of the bank balance, by state, and 0 for every other one",
        None,
        MetricType::Gauge,
    )?;
    for state in RepairState::OPEN {
        ConstGauge::new(f64::from(u8::from(checkpoint.repair_state == Some(state))))
            .encode(repair.encode_family(&[("state", state.name())])?)?;
    }
    gauge(
        encoder,
        "jaypay_bank_balance_checkpoint_repair_without_progress_seconds",
        "Seconds since the open repair of the checkpoint of the bank balance last moved forward, a failure or an incomplete read aside, 0 without one",
        checkpoint.repair_without_progress_seconds,
    )?;
    gauge(
        encoder,
        "jaypay_bank_balance_checkpoint_candidate_seconds",
        "Seconds since two reads confirmed the candidate that waits for the approval of a person, 0 without one",
        checkpoint.candidate_seconds,
    )?;
    gauge(
        encoder,
        "jaypay_bank_balance_checkpoint_verification_owed_seconds",
        "Seconds since the head the checkpoint of the bank balance owes a verification was written, 0 when none is owed",
        checkpoint.verification_owed_seconds,
    )?;
    gauge(
        encoder,
        "jaypay_bank_balance_recount_work_open",
        "Open works that recount the days of the bank balance a replaced checkpoint or an accepted finding changed",
        checkpoint.recount_work_open as f64,
    )?;
    gauge(
        encoder,
        "jaypay_bank_balance_recount_work_oldest_seconds",
        "Seconds since the oldest open recount work of the bank balance started, 0 without one",
        checkpoint.recount_work_oldest_seconds,
    )
}
