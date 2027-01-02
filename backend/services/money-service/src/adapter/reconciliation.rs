use std::{
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant},
};

use jaypay_business_zone::BusinessZone;
use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection, PgPool, Postgres, Transaction, postgres::PgPoolOptions};
use time::OffsetDateTime;
use tracing::{error, warn};

use crate::{
    adapter::{
        adjustment_requests,
        kept_sum::{self, Asked, NotSummed, SumWriter},
        metrics::{LedgerGauges, ReconciliationMetrics, RunsState},
        payout_control::{self, Completed},
    },
    application::{
        Begun, Claim, Ended, Freshness, KeepsTheSum, MISMATCHES_SHOWN, OnDemand, Read, ReadRefused,
        ReconciliationBooks, RunningRun, StoreFailed, Unread,
    },
    domain::{
        AccountBalanceMismatch, AccountTotal, AccountType, BalanceDifferences, ControlResult,
        ControlSeen, Finding, HoldsReserved, Invariant, KeptRun, LedgerRead, MERCHANT_STOP_LIMIT,
        MerchantDifference, Mismatches, RECONCILIATION_ALGORITHM, ReservedMismatch, RoundSeen,
        RunOutcome, RunReason, RunScope, Scoped, UnbalancedEntry, UnknownTotal, WalletMismatch,
        kept_sum::{Part, SumRead, SumUsed, time_beside},
    },
};

const STATEMENT_ENDED: &str = "57014";
const LONGEST_FAILURE: usize = 1000;
const READ_GRACE: Duration = Duration::from_secs(1);
const SUM_GRACE: Duration = Duration::from_millis(250);
const MISSED_SLOTS_LOOKED_AT: Duration = Duration::from_secs(6 * 60 * 60);
pub const RECONCILIATION_POOL: u32 = 3;
pub const RECONCILIATION_POOL_WAIT: Duration = Duration::from_secs(1);
const RECONCILIATION_APPLICATION: &str = "money-service-reconciliation";

const SWEPT: &str = "\
UPDATE ledger_reconciliation_run SET outcome = 'ABANDONED', result = 'INCOMPLETE', \
  ended_at = greatest(clock_timestamp(), started_at), failure = 'The run did not end by its deadline' \
WHERE outcome = 'RUNNING' AND deadline_at + make_interval(secs => $1) < clock_timestamp() \
RETURNING reason";

const SLOT_CLAIMED: &str = "\
INSERT INTO ledger_reconciliation_run (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at) \
SELECT 'SCHEDULED', date_bin(make_interval(secs => $1), clock_timestamp(), timestamptz 'epoch'), $2, $3, 'RUNNING', \
  clock_timestamp(), clock_timestamp() + make_interval(secs => $4) \
ON CONFLICT (slot) WHERE reason = 'SCHEDULED' DO NOTHING \
RETURNING run_id";

const STARTED: &str = "\
INSERT INTO ledger_reconciliation_run \
  (reason, algorithm_version, instance, outcome, started_at, deadline_at) \
VALUES ('ON_DEMAND', $1, $2, 'RUNNING', clock_timestamp(), clock_timestamp() + make_interval(secs => $3)) \
RETURNING run_id";

const ONE_REQUEST_STARTS_AT_A_TIME: &str =
    "SELECT pg_advisory_xact_lock(hashtext('ledger-reconciliation-asked'))";

const SHARED_RUN: &str = "\
SELECT newest.run_id FROM ( \
  SELECT run_id, result, scope, algorithm_version, observed_incarnation, ended_at FROM ledger_reconciliation_run \
  WHERE outcome = 'COMPLETED' \
  ORDER BY read_at DESC, run_id DESC LIMIT 1 \
) newest JOIN payout_control control ON control.incarnation = newest.observed_incarnation \
WHERE newest.result = 'PASS' AND newest.scope = 'CLEAN' AND newest.algorithm_version = $1 \
  AND newest.ended_at BETWEEN clock_timestamp() - make_interval(secs => $2) AND clock_timestamp() \
  AND NOT EXISTS (SELECT 1 FROM ledger_reconciliation_finding finding \
    WHERE finding.run_id = newest.run_id AND finding.invariant = $3)";

const RUNNING_RUN: &str = "\
SELECT run_id, extract(epoch FROM deadline_at - clock_timestamp())::float8 AS ends_within \
FROM ledger_reconciliation_run \
WHERE outcome = 'RUNNING' AND algorithm_version = $1 \
  AND started_at <= clock_timestamp() AND deadline_at > clock_timestamp() \
ORDER BY started_at DESC, run_id DESC LIMIT 1";

const OUTCOME_BY_NOW: &str = "\
SELECT CASE WHEN outcome = 'RUNNING' AND deadline_at < clock_timestamp() THEN 'TIMED_OUT' ELSE outcome END \
FROM ledger_reconciliation_run WHERE run_id = $1";

const COMPLETED: &str = "\
UPDATE ledger_reconciliation_run SET outcome = 'COMPLETED', result = $2, read_at = $3, snapshot_xmin = $4, \
  ended_at = greatest(clock_timestamp(), started_at), entries_counted = $5, lines_counted = $6, wallet_balances = $7, bank_claims = $8, \
  scope = $9, merchant_overflow = $10, merchant_differences = $11, \
  observed_incarnation = $12, observed_revision = $13, \
  built_on_kept_sum_id = $14, increment_lines = $15, tail_lines = $16, sums_agree = $17 \
WHERE run_id = $1 AND outcome = 'RUNNING' AND clock_timestamp() <= deadline_at";

const WITHIN_THE_DEADLINE: &str = "\
SELECT set_config('statement_timeout', left_ms, true), set_config('idle_in_transaction_session_timeout', left_ms, true) \
FROM (SELECT greatest(1, ceil(extract(epoch FROM deadline_at - clock_timestamp()) * 1000))::bigint::text AS left_ms \
      FROM ledger_reconciliation_run WHERE run_id = $1) run";

const PAST_ITS_DEADLINE: &str =
    "SELECT clock_timestamp() > deadline_at FROM ledger_reconciliation_run WHERE run_id = $1";

const ENDED_UNREAD: &str = "\
UPDATE ledger_reconciliation_run SET outcome = $2, result = 'INCOMPLETE', ended_at = greatest(clock_timestamp(), started_at), failure = $3 \
WHERE run_id = $1 AND outcome = 'RUNNING'";

const FOUND: &str = "\
INSERT INTO ledger_reconciliation_finding (run_id, invariant, currency, gating, counted, amount, sample) \
VALUES ($1, $2, $3, $4, $5, $6, $7)";

const MERCHANTS_DIFFERING: &str = "\
INSERT INTO ledger_reconciliation_merchant_difference (run_id, merchant_id, currency, booked, ledger_balance, reserved, open_holds) \
SELECT $1, * FROM unnest($2::bigint[], $3::text[], $4::bigint[], $5::bigint[], $6::bigint[], $7::bigint[])";

const KEPT_MERCHANTS_DIFFERING: &str = "\
SELECT run_id, merchant_id, currency, booked, ledger_balance, reserved, open_holds \
FROM ledger_reconciliation_merchant_difference WHERE run_id = ANY($1) ORDER BY run_id, currency, merchant_id::text";

const TOTALLED: &str = "\
INSERT INTO ledger_reconciliation_total (run_id, account_type, currency, total, lines, open_items, oldest_item_age_seconds, \
  kept_total, kept_lines) \
SELECT $1, * FROM unnest($2::text[], $3::text[], $4::bigint[], $5::bigint[], $6::bigint[], $7::bigint[], \
  $8::bigint[], $9::bigint[])";

const RUNS_KEPT: &str = "\
SELECT run_id, reason, slot, algorithm_version, instance, outcome, result, started_at, \
  deadline_at, read_at, snapshot_xmin, ended_at, entries_counted, lines_counted, failure, \
  scope, merchant_overflow, merchant_differences \
FROM ledger_reconciliation_run WHERE $1::bigint IS NULL OR run_id < $1 ORDER BY run_id DESC LIMIT $2";

const RUN_KEPT: &str = "\
SELECT run_id, reason, slot, algorithm_version, instance, outcome, result, started_at, \
  deadline_at, read_at, snapshot_xmin, ended_at, entries_counted, lines_counted, failure, \
  scope, merchant_overflow, merchant_differences \
FROM ledger_reconciliation_run WHERE run_id = $1";

const LEDGER_OF_A_RUN: &str = "\
SELECT run_id, read_at, ended_at, result, scope, merchant_overflow, merchant_differences, entries_counted, \
  wallet_balances::bigint AS wallet_balances, bank_claims::bigint AS bank_claims \
FROM ledger_reconciliation_run WHERE outcome = 'COMPLETED' AND ($1::bigint IS NULL OR run_id = $1) \
ORDER BY read_at DESC, run_id DESC LIMIT 1";

const STATE: &str = "\
WITH since AS ( \
  SELECT date_bin(make_interval(secs => $1), min(slot) + make_interval(secs => $1) - interval '1 microsecond', \
    timestamptz 'epoch') AS first_slot FROM ledger_reconciliation_run WHERE reason = 'SCHEDULED' \
), slots AS ( \
  SELECT slot FROM generate_series( \
    greatest(date_bin(make_interval(secs => $1), clock_timestamp() - make_interval(secs => $2), timestamptz 'epoch'), \
             (SELECT first_slot FROM since)), \
    date_bin(make_interval(secs => $1), clock_timestamp(), timestamptz 'epoch') - make_interval(secs => $1), \
    make_interval(secs => $1)) AS slot \
) \
SELECT \
  (SELECT extract(epoch FROM max(ended_at))::float8 FROM ledger_reconciliation_run \
     WHERE outcome = 'COMPLETED' AND reason = 'SCHEDULED') AS scheduled_at, \
  (SELECT extract(epoch FROM max(ended_at))::float8 FROM ledger_reconciliation_run \
     WHERE outcome = 'COMPLETED' AND reason = 'ON_DEMAND') AS on_demand_at, \
  (SELECT greatest(extract(epoch FROM clock_timestamp() - coalesce( \
       (SELECT max(read_at) FROM ledger_reconciliation_run WHERE result IN ('PASS', 'NOT_APPLICABLE')), \
       (SELECT min(started_at) FROM ledger_reconciliation_run))), 0)::float8) AS unverified_seconds, \
  (SELECT count(*) FROM slots WHERE NOT EXISTS ( \
     SELECT 1 FROM ledger_reconciliation_run run WHERE run.reason = 'SCHEDULED' AND run.slot = slots.slot)) AS slots_missed, \
  (SELECT count(*) FROM ledger_reconciliation_run WHERE outcome = 'RUNNING') AS running";

const ROUND_SEEN: &str = "\
SELECT usage.round_id, usage.round_amount FROM payout_usage usage \
JOIN payout_control control ON control.incarnation = usage.incarnation WHERE usage.currency = $1";

const ROUND_OPENED: &str = "\
UPDATE payout_usage usage SET round_id = usage.round_id + 1, round_amount = usage.round_amount - $3 \
FROM payout_control control \
WHERE usage.currency = $1 AND usage.round_id = $2 AND usage.round_id < 9223372036854775807 \
  AND usage.incarnation = control.incarnation \
  AND control.enforced_since IS NOT NULL AND control.algorithm_version = $4 \
  AND EXISTS (SELECT 1 FROM payout_total_limit limits WHERE limits.currency = usage.currency) \
  AND NOT EXISTS (SELECT 1 FROM payout_block \
    WHERE scope = 'GLOBAL' AND cause = $5 AND closed_at IS NULL) \
RETURNING usage.round_id, usage.round_amount";

const ROUND_KEPT: &str = "\
UPDATE ledger_reconciliation_run SET payout_round_id = $2, payout_round_carried = $3 WHERE run_id = $1";

const HOLD_OF_0_23_0_ENDED: &str = "\
UPDATE payout_control SET deciding_run_id = NULL, deciding_incarnation = NULL, deciding_revision = NULL \
WHERE deciding_run_id IS NOT NULL";

const SNAPSHOT_TAKEN: &str = "\
SELECT pg_snapshot_xmin(pg_current_snapshot())::text::bigint, statement_timestamp(), \
  set_config('statement_timeout', $1, true)";

macro_rules! summed {
    ($types:literal, $from:literal) => {
        concat!(
            "SELECT account_type, account_owner, currency, sum(total) AS total, min(opened_at) AS opened_at FROM ( \
               SELECT account_type, account_owner, currency, total, opened_at FROM ledger_account_sum \
               WHERE account_type = ANY(",
            $types,
            ") UNION ALL \
               SELECT line.account_type, line.account_owner, line.currency, sum(line.amount), min(entry.recorded_at) \
               FROM ledger_line line JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
               WHERE line.account_type = ANY(",
            $types,
            ") AND line.posting_xid >= ",
            $from,
            "::text::xid8 GROUP BY line.account_type, line.account_owner, line.currency \
             ) kept_and_new GROUP BY account_type, account_owner, currency"
        )
    };
}
pub(super) use summed;

const DEBITS: &str = "\
SELECT account_type, currency, sum(amount)::bigint AS total, count(*) AS lines \
FROM ledger_line GROUP BY account_type, currency";

const OPEN_ITEMS: &str = "\
SELECT account_type, currency, count(*) AS items, \
  greatest(floor(extract(epoch FROM now() - min(opened_at))), 0)::bigint AS oldest FROM ( \
    SELECT line.account_type, line.currency, line.account_owner, min(entry.recorded_at) AS opened_at \
    FROM ledger_line line JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
    WHERE line.account_type = ANY($1) \
    GROUP BY line.account_type, line.currency, line.account_owner HAVING sum(line.amount) <> 0 \
) open_items GROUP BY account_type, currency";

macro_rules! wallets_differing {
    ($part:expr) => {
        concat!(
"\
WITH ledger AS ( \
    ",
$part,
" \
), wallets AS ( \
    SELECT membership_id::text AS membership_id, currency, balance FROM wallet \
), differing AS ( \
    SELECT coalesce(w.membership_id, l.membership_id)::text AS membership_id, \
           coalesce(w.currency, l.currency) AS currency, \
           coalesce(w.balance, 0)::bigint AS wallet_balance, \
           coalesce(l.balance, 0)::bigint AS ledger_balance \
    FROM wallets w FULL JOIN ledger l ON l.membership_id = w.membership_id AND l.currency = w.currency \
    WHERE coalesce(w.balance, 0) <> coalesce(l.balance, 0) \
), placed AS ( \
    SELECT *, row_number() OVER (PARTITION BY currency ORDER BY membership_id) AS place FROM differing \
), counted AS ( \
    SELECT currency, count(*) AS mismatched FROM differing GROUP BY currency \
) \
SELECT c.currency, c.mismatched, p.membership_id, p.wallet_balance, p.ledger_balance \
FROM counted c LEFT JOIN placed p ON p.currency = c.currency AND p.place <= $1 \
ORDER BY c.currency, p.place"
)
    };
}

const WALLETS_DIFFERING: &str = wallets_differing!(
    "SELECT account_owner AS membership_id, currency, -sum(amount) AS balance FROM ledger_line \
     WHERE account_type = 'WALLET' GROUP BY account_owner, currency"
);

pub(super) const WALLETS_DIFFERING_FROM_A_SUM: &str = wallets_differing!(concat!(
    "SELECT account_owner AS membership_id, currency, -total AS balance FROM (",
    summed!("$2", "$3"),
    ") accounts"
));

pub(super) const WALLET_BALANCES: &str = "SELECT coalesce(sum(balance), 0)::bigint FROM wallet";

pub(super) const BANK_CLAIMS: &str = "\
SELECT coalesce(sum(amount), 0)::bigint FROM bank_claim WHERE status IN ('OPEN', 'RECOVERABLE')";

macro_rules! unbalanced_entries {
    ($part:expr) => {
        concat!(
            "\
WITH unbalanced AS ( \
    SELECT currency, entry_key::text AS entry_key, \
           row_number() OVER (PARTITION BY currency ORDER BY entry_key) AS place \
    FROM ledger_line",
            $part,
            " GROUP BY entry_key, currency HAVING sum(amount) <> 0 \
), counted AS ( \
    SELECT currency, count(*) AS mismatched FROM unbalanced GROUP BY currency \
) \
SELECT c.currency, c.mismatched, u.entry_key \
FROM counted c LEFT JOIN unbalanced u ON u.currency = c.currency AND u.place <= $1 \
ORDER BY c.currency, u.place"
        )
    };
}

const UNBALANCED_ENTRIES: &str = unbalanced_entries!("");

pub(super) const UNBALANCED_ENTRIES_SINCE: &str =
    unbalanced_entries!(" WHERE posting_xid >= $2::text::xid8");

const ENTRIES: &str = "\
WITH empty AS MATERIALIZED ( \
    SELECT entry.entry_key FROM ledger_entry entry \
    WHERE NOT EXISTS (SELECT 1 FROM ledger_line line WHERE line.entry_key = entry.entry_key) \
) \
SELECT (SELECT count(*) FROM ledger_entry) AS entries, \
       (SELECT count(*) FROM empty) AS empty, \
       ARRAY(SELECT entry_key::text FROM empty ORDER BY entry_key LIMIT $1) AS shown";

macro_rules! account_balances_differing {
    ($part:expr) => {
        concat!(
"\
WITH ledger AS ( \
    ",
$part,
" \
), held AS ( \
    SELECT account_type, account_owner, currency, \
           sum(authorized - captured - released) AS open_holds \
    FROM ledger_hold WHERE status = 'OPEN' AND account_type <> ALL($3) \
    GROUP BY account_type, account_owner, currency \
), rows AS ( \
    SELECT coalesce(b.account_type, l.account_type) AS account_type, \
           coalesce(b.account_owner, l.account_owner) AS account_owner, \
           coalesce(b.currency, l.currency) AS currency, \
           coalesce(b.booked, 0)::bigint AS booked, \
           coalesce(l.balance, 0)::bigint AS ledger_balance, \
           coalesce(b.reserved, 0)::bigint AS reserved \
    FROM account_balance b FULL JOIN ledger l \
      ON l.account_type = b.account_type AND l.account_owner = b.account_owner \
     AND l.currency = b.currency \
), differing AS MATERIALIZED ( \
    SELECT coalesce(r.account_type, h.account_type)::text AS account_type, \
           coalesce(r.account_owner, h.account_owner)::text AS account_owner, \
           coalesce(r.currency, h.currency) AS currency, \
           coalesce(r.booked, 0)::bigint AS booked, \
           coalesce(r.ledger_balance, 0)::bigint AS ledger_balance, \
           coalesce(r.reserved, 0)::bigint AS reserved, \
           coalesce(h.open_holds, 0)::bigint AS open_holds, \
           (r.account_type IS NOT NULL AND r.account_type = ANY($4) \
            AND r.account_owner ~ '^[1-9][0-9]{0,17}$') AS of_a_merchant \
    FROM rows r FULL JOIN held h \
      ON h.account_type = r.account_type AND h.account_owner = r.account_owner \
     AND h.currency = r.currency \
    WHERE coalesce(r.booked, 0) <> coalesce(r.ledger_balance, 0) \
       OR coalesce(r.reserved, 0) <> coalesce(h.open_holds, 0) \
), placed AS ( \
    SELECT *, row_number() OVER (PARTITION BY currency ORDER BY account_type, account_owner) AS place \
    FROM differing \
), counted AS ( \
    SELECT currency, count(*) AS mismatched FROM differing GROUP BY currency \
), merchants AS ( \
    SELECT count(*) FILTER (WHERE of_a_merchant) AS of_merchants, \
           count(*) FILTER (WHERE NOT of_a_merchant) AS elsewhere FROM differing \
) \
SELECT 'ACCOUNT' AS section, c.currency, c.mismatched, p.account_type, p.account_owner, \
       p.booked, p.ledger_balance, p.reserved, p.open_holds, \
       NULL::bigint AS of_merchants, NULL::bigint AS elsewhere, p.place \
FROM counted c LEFT JOIN placed p ON p.currency = c.currency AND p.place <= $1 \
UNION ALL \
SELECT 'MERCHANT', f.currency, NULL, NULL, f.account_owner, f.booked, f.ledger_balance, \
       f.reserved, f.open_holds, m.of_merchants, m.elsewhere, NULL \
FROM merchants m LEFT JOIN LATERAL ( \
    SELECT account_owner, currency, booked, ledger_balance, reserved, open_holds FROM differing \
    WHERE of_a_merchant ORDER BY currency, account_owner LIMIT $5 \
) f ON true \
ORDER BY 1, 2, 12, 5"
)
    };
}

const ACCOUNT_BALANCES_DIFFERING: &str = account_balances_differing!(
    "SELECT account_type, account_owner, currency, -sum(amount) AS balance FROM ledger_line \
     WHERE account_type = ANY($2) GROUP BY account_type, account_owner, currency"
);

pub(super) const ACCOUNT_BALANCES_DIFFERING_FROM_A_SUM: &str =
    account_balances_differing!(concat!(
        "SELECT account_type, account_owner, currency, -total AS balance FROM (",
        summed!("$2", "$6"),
        ") accounts"
    ));

pub(super) const RESERVED_DIFFERING: &str = "\
WITH held AS ( \
    SELECT account_owner AS membership_id, currency, \
           sum(authorized - captured - released) AS open_holds \
    FROM ledger_hold WHERE status = 'OPEN' AND account_type = 'WALLET' \
    GROUP BY account_owner, currency \
), wallets AS ( \
    SELECT membership_id::text AS membership_id, currency, reserved FROM wallet \
    WHERE reserved <> 0 \
), differing AS ( \
    SELECT coalesce(w.membership_id, h.membership_id)::text AS membership_id, \
           coalesce(w.currency, h.currency) AS currency, \
           coalesce(w.reserved, 0)::bigint AS reserved, \
           coalesce(h.open_holds, 0)::bigint AS open_holds \
    FROM wallets w FULL JOIN held h ON h.membership_id = w.membership_id AND h.currency = w.currency \
    WHERE coalesce(w.reserved, 0) <> coalesce(h.open_holds, 0) \
), placed AS ( \
    SELECT *, row_number() OVER (PARTITION BY currency ORDER BY length(membership_id), membership_id) AS place \
    FROM differing \
), counted AS ( \
    SELECT currency, count(*) AS mismatched FROM differing GROUP BY currency \
) \
SELECT c.currency, c.mismatched, p.membership_id, p.reserved, p.open_holds \
FROM counted c LEFT JOIN placed p ON p.currency = c.currency AND p.place <= $1 \
ORDER BY c.currency, p.place";

#[derive(FromRow)]
pub(super) struct TotalRow {
    pub(super) account_type: String,
    pub(super) currency: String,
    pub(super) total: i64,
    pub(super) lines: i64,
}

#[derive(FromRow)]
pub(super) struct OpenRow {
    account_type: String,
    currency: String,
    items: i64,
    oldest: i64,
}

#[derive(FromRow)]
pub(super) struct WalletRow {
    currency: String,
    mismatched: i64,
    membership_id: Option<String>,
    wallet_balance: Option<i64>,
    ledger_balance: Option<i64>,
}

#[derive(FromRow)]
pub(super) struct ReservedRow {
    currency: String,
    mismatched: i64,
    membership_id: Option<String>,
    reserved: Option<i64>,
    open_holds: Option<i64>,
}

#[derive(FromRow)]
pub(super) struct AccountBalanceRow {
    section: String,
    currency: Option<String>,
    mismatched: Option<i64>,
    account_type: Option<String>,
    account_owner: Option<String>,
    booked: Option<i64>,
    ledger_balance: Option<i64>,
    reserved: Option<i64>,
    open_holds: Option<i64>,
    of_merchants: Option<i64>,
    elsewhere: Option<i64>,
}

#[derive(FromRow)]
pub(super) struct UnbalancedRow {
    currency: String,
    mismatched: i64,
    entry_key: Option<String>,
}

#[derive(FromRow)]
pub(super) struct EntriesRow {
    pub(super) entries: i64,
    pub(super) empty: i64,
    pub(super) shown: Vec<String>,
}

#[derive(FromRow)]
struct RunRow {
    run_id: i64,
    reason: String,
    slot: Option<OffsetDateTime>,
    algorithm_version: i32,
    instance: String,
    outcome: String,
    result: Option<String>,
    started_at: OffsetDateTime,
    deadline_at: OffsetDateTime,
    read_at: Option<OffsetDateTime>,
    snapshot_xmin: Option<i64>,
    ended_at: Option<OffsetDateTime>,
    entries_counted: Option<i64>,
    lines_counted: Option<i64>,
    failure: Option<String>,
    scope: Option<String>,
    merchant_overflow: Option<bool>,
    merchant_differences: Option<i64>,
}

#[derive(FromRow)]
struct KeptMerchantRow {
    run_id: i64,
    merchant_id: i64,
    currency: String,
    booked: i64,
    ledger_balance: i64,
    reserved: i64,
    open_holds: i64,
}

#[derive(FromRow)]
struct FindingRow {
    run_id: i64,
    invariant: String,
    currency: String,
    counted: i64,
    amount: Option<i64>,
    sample: Vec<String>,
}

#[derive(FromRow)]
struct CompletedRow {
    run_id: i64,
    read_at: OffsetDateTime,
    ended_at: OffsetDateTime,
    result: String,
    scope: Option<String>,
    merchant_overflow: Option<bool>,
    merchant_differences: Option<i64>,
    entries_counted: i64,
    wallet_balances: i64,
    bank_claims: i64,
}

fn scoped(
    scope: Option<String>,
    overflow: Option<bool>,
    differences: Option<i64>,
    merchants: Vec<MerchantDifference>,
) -> Result<Option<Scoped>, StoreFailed> {
    let (Some(scope), Some(overflow), Some(differences)) = (scope, overflow, differences) else {
        return Ok(None);
    };
    Ok(Some(Scoped {
        scope: RunScope::named(&scope).ok_or_else(|| unknown("scope", &scope))?,
        overflow,
        differences,
        merchants,
    }))
}

#[derive(FromRow)]
pub(super) struct KeptTotalRow {
    account_type: String,
    currency: String,
    total: i64,
    lines: i64,
    open_items: i64,
    oldest_item_age_seconds: Option<i64>,
}

#[derive(FromRow)]
struct StateRow {
    scheduled_at: Option<f64>,
    on_demand_at: Option<f64>,
    unverified_seconds: Option<f64>,
    slots_missed: i64,
    running: i64,
}

pub struct PgReconciliations {
    writes: PgPool,
    reads: PgPool,
    instance: String,
    ledger: LedgerGauges,
    metrics: ReconciliationMetrics,
    shown: i64,
    business_zone: BusinessZone,
    #[cfg(feature = "failpoints")]
    failpoints: std::sync::Arc<crate::failpoints::FailPointRegistry>,
}

impl PgReconciliations {
    pub fn new(
        writes: PgPool,
        reads: PgPool,
        instance: &str,
        ledger: LedgerGauges,
        metrics: ReconciliationMetrics,
        business_zone: BusinessZone,
    ) -> Self {
        Self {
            writes,
            reads,
            instance: instance.to_owned(),
            ledger,
            metrics,
            shown: MISMATCHES_SHOWN,
            business_zone,
            #[cfg(feature = "failpoints")]
            failpoints: std::sync::Arc::default(),
        }
    }

    #[cfg(feature = "failpoints")]
    #[must_use]
    pub fn with_failpoints(
        mut self,
        failpoints: std::sync::Arc<crate::failpoints::FailPointRegistry>,
    ) -> Self {
        self.failpoints = failpoints;
        self
    }
}

impl PgReconciliations {
    pub fn writes(&self) -> &PgPool {
        &self.writes
    }

    pub fn lift_answered(&self, outcome: &str) {
        self.metrics
            .lift_answered(payout_control::lift_outcome(outcome));
    }

    #[must_use]
    pub fn showing(mut self, shown: i64) -> Self {
        self.shown = shown.clamp(0, MISMATCHES_SHOWN);
        self
    }

    fn sum_writer(&self) -> SumWriter {
        SumWriter {
            writes: self.writes.clone(),
            business_zone: self.business_zone.clone(),
            #[cfg(feature = "failpoints")]
            failpoints: self.failpoints.clone(),
        }
    }

    async fn read_within(&self, claim: &Claim) -> Result<Read, Unread> {
        let mut transaction = self.reads.begin().await.map_err(unread)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(unread)?;
        sqlx::query("SET LOCAL lock_timeout = 0")
            .execute(&mut *transaction)
            .await
            .map_err(unread)?;
        let mut read = read_ledger(&mut transaction, claim, self.shown).await;
        if let Ok(read) = &mut read
            && read.sum.is_none()
            && let Some(within) = time_beside(claim.reason, claim.left())
        {
            let beside =
                kept_sum::beside_the_whole_reading(&mut transaction, read, self.shown, within);
            match tokio::time::timeout(within + SUM_GRACE, beside).await {
                Ok(Ok(sum)) => read.sum = Some(sum),
                Ok(Err(failure)) => warn!(
                    run_id = read.run_id,
                    error = %failure,
                    "The kept sum of the ledger was not read, so the whole reading stands without it"
                ),
                Err(_) => {
                    warn!(
                        run_id = read.run_id,
                        "The kept sum of the ledger was not read in its time, so the whole reading stands without it"
                    );
                    drop(transaction);
                    return Ok(read.clone());
                }
            }
        }
        if let Err(not_rolled_back) = transaction.rollback().await {
            jaypay_common::database::noted(&not_rolled_back);
        }
        read
    }

    async fn past_its_deadline(&self, claim: &Claim) -> Result<bool, StoreFailed> {
        sqlx::query_scalar(PAST_ITS_DEADLINE)
            .bind(claim.run_id)
            .fetch_one(&self.writes)
            .await
            .map_err(failed)
    }

    fn ended(&self, claim: &Claim, outcome: RunOutcome, result: ControlResult) -> Ended {
        self.metrics
            .ended(claim.reason, outcome, result, claim.started.elapsed());
        Ended::Kept(outcome, result)
    }

    async fn findings_of(&self, runs: &[i64]) -> Result<HashMap<i64, Vec<Finding>>, StoreFailed> {
        let rows = sqlx::query_as::<_, FindingRow>(
            "SELECT run_id, invariant, currency, counted, amount::bigint AS amount, sample \
             FROM ledger_reconciliation_finding WHERE run_id = ANY($1) ORDER BY run_id, invariant, currency",
        )
        .bind(runs)
        .fetch_all(&self.writes)
        .await
        .map_err(failed)?;
        let mut found: HashMap<i64, Vec<Finding>> = HashMap::new();
        for row in rows {
            found.entry(row.run_id).or_default().push(Finding {
                invariant: Invariant::named(&row.invariant)
                    .ok_or_else(|| unknown("invariant", &row.invariant))?,
                currency: row.currency,
                counted: row.counted,
                amount: row.amount,
                sample: row.sample,
            });
        }
        Ok(found)
    }

    async fn merchants_of(
        &self,
        runs: &[i64],
    ) -> Result<HashMap<i64, Vec<MerchantDifference>>, StoreFailed> {
        let rows = sqlx::query_as::<_, KeptMerchantRow>(KEPT_MERCHANTS_DIFFERING)
            .bind(runs)
            .fetch_all(&self.writes)
            .await
            .map_err(failed)?;
        let mut found: HashMap<i64, Vec<MerchantDifference>> = HashMap::new();
        for row in rows {
            found
                .entry(row.run_id)
                .or_default()
                .push(MerchantDifference {
                    merchant_id: row.merchant_id,
                    currency: row.currency,
                    booked: row.booked,
                    ledger_balance: row.ledger_balance,
                    reserved: row.reserved,
                    open_holds: row.open_holds,
                });
        }
        Ok(found)
    }

    async fn kept_rows(&self, rows: Vec<RunRow>) -> Result<Vec<KeptRun>, StoreFailed> {
        let ids: Vec<i64> = rows.iter().map(|row| row.run_id).collect();
        let mut findings = self.findings_of(&ids).await?;
        let mut merchants = self.merchants_of(&ids).await?;
        rows.into_iter()
            .map(|row| {
                Ok(KeptRun {
                    scoped: scoped(
                        row.scope,
                        row.merchant_overflow,
                        row.merchant_differences,
                        merchants.remove(&row.run_id).unwrap_or_default(),
                    )?,
                    run_id: row.run_id,
                    reason: RunReason::named(&row.reason)
                        .ok_or_else(|| unknown("reason", &row.reason))?,
                    slot: row.slot,
                    algorithm_version: row.algorithm_version,
                    instance: row.instance,
                    outcome: RunOutcome::named(&row.outcome)
                        .ok_or_else(|| unknown("outcome", &row.outcome))?,
                    result: row
                        .result
                        .map(|result| {
                            ControlResult::named(&result).ok_or_else(|| unknown("result", &result))
                        })
                        .transpose()?,
                    started_at: row.started_at,
                    deadline_at: row.deadline_at,
                    read_at: row.read_at,
                    snapshot_xmin: row.snapshot_xmin,
                    ended_at: row.ended_at,
                    entries_counted: row.entries_counted,
                    lines_counted: row.lines_counted,
                    failure: row.failure,
                    findings: findings.remove(&row.run_id).unwrap_or_default(),
                })
            })
            .collect()
    }

    async fn kept_ledger(
        &self,
        run_id: Option<i64>,
    ) -> Result<Option<(CompletedRow, LedgerRead, Vec<Finding>)>, StoreFailed> {
        let Some(run) = sqlx::query_as::<_, CompletedRow>(LEDGER_OF_A_RUN)
            .bind(run_id)
            .fetch_optional(&self.writes)
            .await
            .map_err(failed)?
        else {
            return Ok(None);
        };
        let kept = sqlx::query_as::<_, KeptTotalRow>(
            "SELECT account_type, currency, total::bigint AS total, lines, open_items, oldest_item_age_seconds \
             FROM ledger_reconciliation_total WHERE run_id = $1",
        )
        .bind(run.run_id)
        .fetch_all(&self.writes)
        .await
        .map_err(failed)?;
        let (totals, unknown_totals) = totals(kept);
        let findings = self
            .findings_of(&[run.run_id])
            .await?
            .remove(&run.run_id)
            .unwrap_or_default();
        let counted = |invariant| {
            findings
                .iter()
                .filter(|finding| finding.invariant == invariant)
                .map(|finding| (finding.currency.clone(), finding.counted))
                .collect::<BTreeMap<String, i64>>()
        };
        let ledger = LedgerRead {
            totals,
            unknown_totals,
            entries: run.entries_counted,
            wallet_balances: run.wallet_balances,
            bank_claims: run.bank_claims,
            empty_entries: counted(Invariant::EmptyEntry).values().sum(),
            empty_entries_shown: Vec::new(),
            unbalanced_entries: Mismatches {
                counted: counted(Invariant::UnbalancedEntry),
                shown: Vec::new(),
            },
            mismatched_wallets: Mismatches {
                counted: counted(Invariant::WalletDiffers),
                shown: Vec::new(),
            },
            mismatched_account_balances: Mismatches {
                counted: counted(Invariant::AccountBalanceDiffers),
                shown: Vec::new(),
            },
            mismatched_reserved: Mismatches {
                counted: counted(Invariant::ReservedDiffers),
                shown: Vec::new(),
            },
            balance_differences: BalanceDifferences::default(),
        };
        Ok(Some((run, ledger, findings)))
    }

    async fn shared_by(
        &self,
        connection: &mut PgConnection,
        shared_for: Duration,
    ) -> Result<Option<i64>, StoreFailed> {
        sqlx::query_scalar(SHARED_RUN)
            .bind(RECONCILIATION_ALGORITHM)
            .bind(seconds(shared_for))
            .bind(Invariant::ReservedDiffers.name())
            .fetch_optional(connection)
            .await
            .map_err(failed)
    }

    async fn answer_of(&self, run_id: i64) -> Result<OnDemand, StoreFailed> {
        let Some((run, ledger, findings)) = self.kept_ledger(Some(run_id)).await? else {
            return Err(unknown("run", &run_id.to_string()));
        };
        let merchants = self.merchants_of(&[run_id]).await?.remove(&run_id);
        Ok(OnDemand {
            run_id,
            read_at: run.read_at,
            result: ControlResult::named(&run.result)
                .ok_or_else(|| unknown("result", &run.result))?,
            reconciliation: ledger.reconciliation(),
            scoped: scoped(
                run.scope,
                run.merchant_overflow,
                run.merchant_differences,
                merchants.unwrap_or_default(),
            )?
            .ok_or_else(|| unknown("scope", "none"))?,
            findings,
            freshness: Freshness::Shared,
        })
    }

    fn claimed(&self, run_id: i64, started: Instant, budget: Duration) -> Claim {
        Claim {
            run_id,
            reason: RunReason::OnDemand,
            started,
            budget,
            lift: None,
        }
    }

    async fn run_started(
        &self,
        connection: &mut PgConnection,
        budget: Duration,
    ) -> Result<i64, StoreFailed> {
        sqlx::query_scalar(STARTED)
            .bind(RECONCILIATION_ALGORITHM)
            .bind(&self.instance)
            .bind(seconds(budget))
            .fetch_one(connection)
            .await
            .map_err(failed)
    }
}

pub fn reconciliation_pool(database: &Database, size: u32) -> PgPool {
    let options = (*database.pool().connect_options())
        .clone()
        .application_name(RECONCILIATION_APPLICATION);
    PgPoolOptions::new()
        .max_connections(size)
        .acquire_timeout(RECONCILIATION_POOL_WAIT)
        .connect_lazy_with(options)
}

async fn within_budget(
    transaction: &mut Transaction<'static, Postgres>,
    claim: &Claim,
) -> Result<(), Unread> {
    let left = claim.left().as_millis().max(1);
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(left.to_string())
        .execute(&mut **transaction)
        .await
        .map_err(unread)?;
    Ok(())
}

pub(super) struct Seen {
    pub(super) snapshot_xmin: i64,
    pub(super) read_at: OffsetDateTime,
    pub(super) control: Option<ControlSeen>,
    pub(super) round: Option<RoundSeen>,
}

async fn seen_in(
    transaction: &mut Transaction<'static, Postgres>,
    claim: &Claim,
) -> Result<Seen, Unread> {
    let (snapshot_xmin, read_at, _): (i64, OffsetDateTime, String) = sqlx::query_as(SNAPSHOT_TAKEN)
        .bind(claim.left().as_millis().max(1).to_string())
        .fetch_one(&mut **transaction)
        .await
        .map_err(unread)?;
    let control = payout_control::seen(transaction).await.map_err(unread)?;
    let round = sqlx::query_as::<_, (i64, i64)>(ROUND_SEEN)
        .bind(crate::domain::CURRENCY)
        .fetch_optional(&mut **transaction)
        .await
        .map_err(unread)?
        .map(|(round_id, amount)| RoundSeen { round_id, amount });
    Ok(Seen {
        snapshot_xmin,
        read_at,
        control,
        round,
    })
}

async fn read_ledger(
    transaction: &mut Transaction<'static, Postgres>,
    claim: &Claim,
    shown: i64,
) -> Result<Read, Unread> {
    let seen = seen_in(transaction, claim).await?;
    let asked = match claim.reason {
        RunReason::OnDemand => {
            let asked = kept_sum::asked(transaction, &seen, shown, claim.left())
                .await
                .map_err(unsummed)?;
            within_budget(transaction, claim).await?;
            asked
        }
        RunReason::Scheduled => Asked::NoSumServes,
    };
    let (ledger, used) = match asked {
        Asked::Read(ledger, used) => (*ledger, Some(used)),
        Asked::TheSumIsNotTheLedger(used) => {
            (whole_ledger(transaction, claim, shown).await?, Some(used))
        }
        Asked::NoSumServes => (whole_ledger(transaction, claim, shown).await?, None),
    };
    Ok(Read {
        run_id: claim.run_id,
        ledger,
        read_at: seen.read_at,
        snapshot_xmin: seen.snapshot_xmin,
        control: seen.control,
        round: seen.round,
        sum: used.map(|used| SumRead {
            used: Some(used),
            next: None,
        }),
    })
}

async fn whole_ledger(
    transaction: &mut Transaction<'static, Postgres>,
    claim: &Claim,
    shown: i64,
) -> Result<LedgerRead, Unread> {
    let debits = sqlx::query_as::<_, TotalRow>(DEBITS)
        .fetch_all(&mut **transaction)
        .await
        .map_err(unread)?;
    within_budget(transaction, claim).await?;
    let open = sqlx::query_as::<_, OpenRow>(OPEN_ITEMS)
        .bind(names(|kind| kind.control().open_items))
        .fetch_all(&mut **transaction)
        .await
        .map_err(unread)?;
    within_budget(transaction, claim).await?;
    let wallets = sqlx::query_as::<_, WalletRow>(WALLETS_DIFFERING)
        .bind(shown)
        .fetch_all(&mut **transaction)
        .await
        .map_err(unread)?;
    let wallet_balances = scalar(transaction, claim, WALLET_BALANCES).await?;
    let bank_claims = scalar(transaction, claim, BANK_CLAIMS).await?;
    within_budget(transaction, claim).await?;
    let unbalanced = sqlx::query_as::<_, UnbalancedRow>(UNBALANCED_ENTRIES)
        .bind(shown)
        .fetch_all(&mut **transaction)
        .await
        .map_err(unread)?;
    within_budget(transaction, claim).await?;
    let entries = sqlx::query_as::<_, EntriesRow>(ENTRIES)
        .bind(shown)
        .fetch_one(&mut **transaction)
        .await
        .map_err(unread)?;
    within_budget(transaction, claim).await?;
    let bounds = differing_bounds();
    let balances = sqlx::query_as::<_, AccountBalanceRow>(ACCOUNT_BALANCES_DIFFERING)
        .bind(shown)
        .bind(bounds.with_a_balance_row)
        .bind(bounds.held_in_the_wallet)
        .bind(bounds.of_one_merchant)
        .bind(bounds.merchants_listed)
        .fetch_all(&mut **transaction)
        .await
        .map_err(unread)?;
    let (mismatched_account_balances, balance_differences) = account_balances_of(balances);
    within_budget(transaction, claim).await?;
    let reserved = sqlx::query_as::<_, ReservedRow>(RESERVED_DIFFERING)
        .bind(shown)
        .fetch_all(&mut **transaction)
        .await
        .map_err(unread)?;
    let (totals, unknown_totals) = totals(with_open_items(debits, open));
    Ok(LedgerRead {
        totals,
        unknown_totals,
        entries: entries.entries,
        wallet_balances,
        bank_claims,
        empty_entries: entries.empty,
        empty_entries_shown: entries.shown,
        unbalanced_entries: unbalanced_of(unbalanced),
        mismatched_wallets: wallets_of(wallets),
        mismatched_account_balances,
        mismatched_reserved: reserved_of(reserved),
        balance_differences,
    })
}

pub(super) fn reserved_of(rows: Vec<ReservedRow>) -> Mismatches<ReservedMismatch> {
    mismatches(rows, |row| {
        (
            row.currency.clone(),
            row.mismatched,
            row.membership_id.map(|membership_id| ReservedMismatch {
                membership_id,
                currency: row.currency,
                reserved: row.reserved.unwrap_or_default(),
                open_holds: row.open_holds.unwrap_or_default(),
            }),
        )
    })
}

pub(super) fn unbalanced_of(rows: Vec<UnbalancedRow>) -> Mismatches<UnbalancedEntry> {
    mismatches(rows, |row| {
        (
            row.currency.clone(),
            row.mismatched,
            row.entry_key.map(|entry_key| UnbalancedEntry {
                entry_key,
                currency: row.currency,
            }),
        )
    })
}

pub(super) fn wallets_of(rows: Vec<WalletRow>) -> Mismatches<WalletMismatch> {
    mismatches(rows, |row| {
        (
            row.currency.clone(),
            row.mismatched,
            row.membership_id.map(|membership_id| WalletMismatch {
                membership_id,
                currency: row.currency,
                wallet_balance: row.wallet_balance.unwrap_or_default(),
                ledger_balance: row.ledger_balance.unwrap_or_default(),
            }),
        )
    })
}

pub(super) fn account_balances_of(
    rows: Vec<AccountBalanceRow>,
) -> (Mismatches<AccountBalanceMismatch>, BalanceDifferences) {
    let (of_merchants, rows): (Vec<_>, Vec<_>) =
        rows.into_iter().partition(|row| row.section == "MERCHANT");
    let mismatched = mismatches(rows, |row| {
        let currency = row.currency.unwrap_or_default();
        (
            currency.clone(),
            row.mismatched.unwrap_or_default(),
            row.account_type.map(|account_type| AccountBalanceMismatch {
                account_type,
                account_owner: row.account_owner.unwrap_or_default(),
                currency,
                booked: row.booked.unwrap_or_default(),
                ledger_balance: row.ledger_balance.unwrap_or_default(),
                reserved: row.reserved.unwrap_or_default(),
                open_holds: row.open_holds.unwrap_or_default(),
            }),
        )
    });
    (mismatched, balance_differences(of_merchants))
}

pub(super) struct DifferingBounds {
    pub(super) with_a_balance_row: Vec<String>,
    pub(super) held_in_the_wallet: Vec<String>,
    pub(super) of_one_merchant: Vec<String>,
    pub(super) merchants_listed: i64,
}

pub(super) fn differing_bounds() -> DifferingBounds {
    DifferingBounds {
        with_a_balance_row: names(AccountType::keeps_a_balance_row),
        held_in_the_wallet: names(|kind| kind.control().holds == HoldsReserved::InTheWallet),
        of_one_merchant: names(AccountType::differs_for_one_merchant),
        merchants_listed: i64::try_from(MERCHANT_STOP_LIMIT + 1).unwrap_or(i64::MAX),
    }
}

async fn scalar(
    transaction: &mut Transaction<'static, Postgres>,
    claim: &Claim,
    sql: &'static str,
) -> Result<i64, Unread> {
    within_budget(transaction, claim).await?;
    sqlx::query_scalar(sql)
        .fetch_one(&mut **transaction)
        .await
        .map_err(unread)
}

pub(super) fn names(covered: impl Fn(AccountType) -> bool) -> Vec<String> {
    AccountType::ALL
        .into_iter()
        .filter(|kind| covered(*kind))
        .map(|kind| kind.name().to_owned())
        .collect()
}

fn mismatches<R, T>(rows: Vec<R>, read: impl Fn(R) -> (String, i64, Option<T>)) -> Mismatches<T> {
    let mut found = Mismatches::default();
    for row in rows {
        let (currency, counted, shown) = read(row);
        found.counted.insert(currency, counted);
        found.shown.extend(shown);
    }
    found
}

fn balance_differences(rows: Vec<AccountBalanceRow>) -> BalanceDifferences {
    let mut differences = BalanceDifferences::default();
    for row in rows {
        differences.of_merchants = row.of_merchants.unwrap_or_default();
        differences.elsewhere = row.elsewhere.unwrap_or_default();
        let (Some(owner), Some(currency)) = (row.account_owner, row.currency) else {
            continue;
        };
        differences.first.push(MerchantDifference {
            merchant_id: owner.parse().unwrap_or_default(),
            currency,
            booked: row.booked.unwrap_or_default(),
            ledger_balance: row.ledger_balance.unwrap_or_default(),
            reserved: row.reserved.unwrap_or_default(),
            open_holds: row.open_holds.unwrap_or_default(),
        });
    }
    differences
}

pub(super) fn with_open_items(debits: Vec<TotalRow>, open: Vec<OpenRow>) -> Vec<KeptTotalRow> {
    let mut open: HashMap<(String, String), OpenRow> = open
        .into_iter()
        .map(|row| ((row.account_type.clone(), row.currency.clone()), row))
        .collect();
    debits
        .into_iter()
        .map(|row| {
            let items = open.remove(&(row.account_type.clone(), row.currency.clone()));
            KeptTotalRow {
                account_type: row.account_type,
                currency: row.currency,
                total: row.total,
                lines: row.lines,
                open_items: items.as_ref().map_or(0, |items| items.items),
                oldest_item_age_seconds: items.map(|items| items.oldest),
            }
        })
        .collect()
}

pub(super) fn totals(rows: Vec<KeptTotalRow>) -> (Vec<AccountTotal>, Vec<UnknownTotal>) {
    let mut known = Vec::new();
    let mut unknown = Vec::new();
    for row in rows {
        match AccountType::named(&row.account_type) {
            Some(account_type) => known.push(AccountTotal {
                account_type,
                currency: row.currency,
                total: row.total,
                lines: row.lines,
                open_items: row.open_items,
                oldest_item_age_seconds: row.oldest_item_age_seconds,
            }),
            None => unknown.push(UnknownTotal {
                account_type: row.account_type,
                currency: row.currency,
                total: row.total,
                lines: row.lines,
            }),
        }
    }
    (known, unknown)
}

fn unread(failure: sqlx::Error) -> Unread {
    jaypay_common::database::noted(&failure);
    let reason: String = failure.to_string().chars().take(LONGEST_FAILURE).collect();
    match &failure {
        sqlx::Error::PoolTimedOut => Unread::Busy(reason),
        sqlx::Error::Database(database) if database.code().as_deref() == Some(STATEMENT_ENDED) => {
            Unread::TimedOut(reason)
        }
        _ => Unread::Failed(reason),
    }
}

fn unsummed(failure: NotSummed) -> Unread {
    match failure {
        NotSummed::Database(failure) => unread(failure),
        NotSummed::OutOfRange => Unread::Failed(NotSummed::OutOfRange.to_string()),
    }
}

fn failed(failure: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&failure);
    error!(error = %failure, "The store of the reconciliation of the ledger failed");
    StoreFailed
}

fn unknown(what: &str, value: &str) -> StoreFailed {
    error!(
        what,
        value, "The store of the reconciliation of the ledger holds a value it does not know"
    );
    StoreFailed
}

fn seconds(duration: Duration) -> f64 {
    duration.as_secs_f64()
}

enum Keeping {
    Kept,
    Late,
    ControlNotHeld,
}

async fn keep_within_the_deadline(
    transaction: &mut Transaction<'static, Postgres>,
    claim: &Claim,
    read: &Read,
    result: ControlResult,
    findings: &[Finding],
    scoped: &Scoped,
) -> Result<Keeping, sqlx::Error> {
    let wait = claim.left().min(payout_control::WAIT_OF_A_COMMAND);
    let Some(control) = payout_control::changing(transaction, wait).await?.fenced() else {
        return Ok(Keeping::ControlNotHeld);
    };
    sqlx::query(WITHIN_THE_DEADLINE)
        .bind(claim.run_id)
        .execute(&mut **transaction)
        .await?;
    keep_findings(transaction, claim.run_id, findings).await?;
    keep_totals(transaction, claim.run_id, read).await?;
    keep_merchants(transaction, claim.run_id, &scoped.merchants).await?;
    sqlx::query(WITHIN_THE_DEADLINE)
        .bind(claim.run_id)
        .execute(&mut **transaction)
        .await?;
    let used = read.sum.as_ref().and_then(|sum| sum.used.as_ref());
    let completed = sqlx::query(COMPLETED)
        .bind(claim.run_id)
        .bind(result.name())
        .bind(read.read_at)
        .bind(read.snapshot_xmin)
        .bind(read.ledger.entries)
        .bind(read.ledger.lines())
        .bind(read.ledger.wallet_balances)
        .bind(read.ledger.bank_claims)
        .bind(scoped.scope.name())
        .bind(scoped.overflow)
        .bind(scoped.differences)
        .bind(read.control.map(|seen| seen.incarnation))
        .bind(read.control.map(|seen| seen.revision))
        .bind(used.map(|sum| sum.kept_sum_id))
        .bind(used.map(|sum| sum.increment_lines))
        .bind(used.map(|sum| sum.tail_lines))
        .bind(used.and_then(SumUsed::agrees))
        .execute(&mut **transaction)
        .await?
        .rows_affected();
    if completed != 1 {
        return Ok(Keeping::Late);
    }
    let completed = Completed {
        run_id: claim.run_id,
        result,
        clean: scoped.scope == RunScope::Clean,
        seen: read.control,
        lift: claim.lift.as_ref(),
    };
    match control {
        Some(control) => {
            payout_control::run_completed(transaction, control, completed).await?;
            if let Some(round) = round_to_open(read, result, scoped, control) {
                open_the_round(transaction, claim.run_id, round).await?;
            }
        }
        None => error!(
            run_id = claim.run_id,
            "The row of the control of the payouts is missing, so the result of a run is kept without a block"
        ),
    }
    Ok(Keeping::Kept)
}

fn round_to_open(
    read: &Read,
    result: ControlResult,
    scoped: &Scoped,
    control: payout_control::Control,
) -> Option<RoundSeen> {
    let read_this_control = read.control.is_some_and(|seen| {
        seen.incarnation == control.incarnation && seen.revision == control.revision
    });
    (result == ControlResult::Pass && scoped.scope == RunScope::Clean && read_this_control)
        .then_some(read.round)
        .flatten()
}

async fn open_the_round(
    connection: &mut PgConnection,
    run_id: i64,
    seen: RoundSeen,
) -> Result<(), sqlx::Error> {
    let opened = sqlx::query_as::<_, (i64, i64)>(ROUND_OPENED)
        .bind(crate::domain::CURRENCY)
        .bind(seen.round_id)
        .bind(seen.amount)
        .bind(RECONCILIATION_ALGORITHM)
        .bind(payout_control::STAFF)
        .fetch_optional(&mut *connection)
        .await?;
    let Some((round_id, carried)) = opened else {
        return Ok(());
    };
    sqlx::query(ROUND_KEPT)
        .bind(run_id)
        .bind(round_id)
        .bind(carried)
        .execute(&mut *connection)
        .await?;
    sqlx::query(HOLD_OF_0_23_0_ENDED)
        .execute(&mut *connection)
        .await?;
    Ok(())
}

fn late() -> Unread {
    Unread::TimedOut("The result of the run was not kept before its deadline".to_owned())
}

async fn keep_findings(
    connection: &mut PgConnection,
    run_id: i64,
    findings: &[Finding],
) -> Result<(), sqlx::Error> {
    for finding in findings {
        sqlx::query(FOUND)
            .bind(run_id)
            .bind(finding.invariant.name())
            .bind(&finding.currency)
            .bind(finding.invariant.gating())
            .bind(finding.counted)
            .bind(finding.amount)
            .bind(&finding.sample)
            .execute(&mut *connection)
            .await?;
    }
    Ok(())
}

async fn keep_merchants(
    connection: &mut PgConnection,
    run_id: i64,
    merchants: &[MerchantDifference],
) -> Result<(), sqlx::Error> {
    if merchants.is_empty() {
        return Ok(());
    }
    sqlx::query(MERCHANTS_DIFFERING)
        .bind(run_id)
        .bind(
            merchants
                .iter()
                .map(|row| row.merchant_id)
                .collect::<Vec<_>>(),
        )
        .bind(
            merchants
                .iter()
                .map(|row| row.currency.clone())
                .collect::<Vec<_>>(),
        )
        .bind(merchants.iter().map(|row| row.booked).collect::<Vec<_>>())
        .bind(
            merchants
                .iter()
                .map(|row| row.ledger_balance)
                .collect::<Vec<_>>(),
        )
        .bind(merchants.iter().map(|row| row.reserved).collect::<Vec<_>>())
        .bind(
            merchants
                .iter()
                .map(|row| row.open_holds)
                .collect::<Vec<_>>(),
        )
        .execute(&mut *connection)
        .await?;
    Ok(())
}

async fn keep_totals(
    connection: &mut PgConnection,
    run_id: i64,
    read: &Read,
) -> Result<(), sqlx::Error> {
    let ledger = &read.ledger;
    let known = ledger.totals.iter().map(|total| {
        (
            total.account_type.name(),
            &total.currency,
            total.total,
            total.lines,
            total.open_items,
            total.oldest_item_age_seconds,
        )
    });
    let unknown = ledger.unknown_totals.iter().map(|total| {
        (
            total.account_type.as_str(),
            &total.currency,
            total.total,
            total.lines,
            0,
            None,
        )
    });
    let totals: Vec<_> = known.chain(unknown).collect();
    if totals.is_empty() {
        return Ok(());
    }
    let next = read.sum.as_ref().and_then(|sum| sum.next.as_ref());
    let kept: Vec<Option<Part>> = totals
        .iter()
        .map(|total| {
            next.map(|next| {
                next.totals
                    .get(&(total.0.to_owned(), total.1.clone()))
                    .copied()
                    .unwrap_or_default()
            })
        })
        .collect();
    sqlx::query(TOTALLED)
        .bind(run_id)
        .bind(totals.iter().map(|total| total.0).collect::<Vec<_>>())
        .bind(
            totals
                .iter()
                .map(|total| total.1.clone())
                .collect::<Vec<_>>(),
        )
        .bind(totals.iter().map(|total| total.2).collect::<Vec<_>>())
        .bind(totals.iter().map(|total| total.3).collect::<Vec<_>>())
        .bind(totals.iter().map(|total| total.4).collect::<Vec<_>>())
        .bind(totals.iter().map(|total| total.5).collect::<Vec<_>>())
        .bind(
            kept.iter()
                .map(|part| part.map(|part| part.total))
                .collect::<Vec<_>>(),
        )
        .bind(
            kept.iter()
                .map(|part| part.map(|part| part.lines))
                .collect::<Vec<_>>(),
        )
        .execute(&mut *connection)
        .await?;
    Ok(())
}

impl PgReconciliations {
    async fn finish_once(&self, claim: &Claim, read: &Read) -> Result<Option<Ended>, StoreFailed> {
        let findings = read.ledger.findings();
        let result = ControlResult::of(&findings, read.ledger.lines());
        let scoped = read.ledger.scoped(&findings);
        let mut transaction = self.writes.begin().await.map_err(failed)?;
        let kept =
            keep_within_the_deadline(&mut transaction, claim, read, result, &findings, &scoped)
                .await;
        let failure = match kept {
            Ok(Keeping::Kept) => {
                failpoint_in!(self.failpoints, RECONCILE_BEFORE_COMMIT);
                match transaction.commit().await {
                    Ok(()) => return Ok(Some(self.ended(claim, RunOutcome::Completed, result))),
                    Err(failure) => failure,
                }
            }
            Ok(Keeping::Late) => {
                if let Err(not_rolled_back) = transaction.rollback().await {
                    jaypay_common::database::noted(&not_rolled_back);
                }
                return self.not_read(claim, &late()).await.map(Some);
            }
            Ok(Keeping::ControlNotHeld) => {
                if let Err(not_rolled_back) = transaction.rollback().await {
                    jaypay_common::database::noted(&not_rolled_back);
                }
                self.metrics.not_kept("finish");
                if claim.left().is_zero() {
                    error!(
                        run_id = claim.run_id,
                        "The control of the payouts was not held to keep the result of a run before its deadline"
                    );
                    return self.not_read(claim, &late()).await.map(Some);
                }
                warn!(
                    run_id = claim.run_id,
                    "The control of the payouts was not held to keep the result of a run, so it is tried again"
                );
                return Ok(None);
            }
            Err(failure) => {
                if let Err(not_rolled_back) = transaction.rollback().await {
                    jaypay_common::database::noted(&not_rolled_back);
                }
                failure
            }
        };
        if !self.past_its_deadline(claim).await? {
            self.metrics.not_kept("finish");
            return Err(failed(failure));
        }
        jaypay_common::database::noted(&failure);
        warn!(
            run_id = claim.run_id,
            error = %failure,
            "The result of a reconciliation of the ledger was not kept before the deadline of its run"
        );
        self.not_read(claim, &late()).await.map(Some)
    }
}

impl ReconciliationBooks for PgReconciliations {
    async fn claim_slot(
        &self,
        every: Duration,
        budget: Duration,
    ) -> Result<Option<Claim>, StoreFailed> {
        let started = Instant::now();
        if every.is_zero() || budget.is_zero() {
            return Ok(None);
        }
        let run_id = sqlx::query_scalar::<_, i64>(SLOT_CLAIMED)
            .bind(seconds(every))
            .bind(RECONCILIATION_ALGORITHM)
            .bind(&self.instance)
            .bind(seconds(budget))
            .fetch_optional(&self.writes)
            .await
            .map_err(failed)?;
        Ok(run_id.map(|run_id| Claim {
            reason: RunReason::Scheduled,
            ..self.claimed(run_id, started, budget)
        }))
    }

    async fn sweep(&self, abandoned_after: Duration) -> Result<u64, StoreFailed> {
        let swept: Vec<String> = sqlx::query_scalar(SWEPT)
            .bind(seconds(abandoned_after))
            .fetch_all(&self.writes)
            .await
            .map_err(failed)?;
        for reason in swept.iter().filter_map(|reason| RunReason::named(reason)) {
            self.metrics.abandoned(reason);
        }
        Ok(swept.len() as u64)
    }

    async fn start(&self, budget: Duration) -> Result<Claim, StoreFailed> {
        let started = Instant::now();
        let mut connection = self.writes.acquire().await.map_err(failed)?;
        let run_id = self.run_started(&mut connection, budget).await?;
        Ok(self.claimed(run_id, started, budget))
    }

    async fn start_unless_shared(
        &self,
        budget: Duration,
        shared_for: Duration,
    ) -> Result<Begun, StoreFailed> {
        let mut transaction = self.writes.begin().await.map_err(failed)?;
        payout_control::wait_at_most(&mut transaction, payout_control::WAIT_OF_A_COMMAND)
            .await
            .map_err(failed)?;
        sqlx::query(ONE_REQUEST_STARTS_AT_A_TIME)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        if let Some(run_id) = self.shared_by(&mut transaction, shared_for).await? {
            transaction.commit().await.map_err(failed)?;
            return Ok(Begun::Kept(Box::new(self.answer_of(run_id).await?)));
        }
        let running = sqlx::query_as::<_, (i64, f64)>(RUNNING_RUN)
            .bind(RECONCILIATION_ALGORITHM)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(failed)?;
        if let Some((run_id, ends_within)) = running {
            transaction.commit().await.map_err(failed)?;
            return Ok(Begun::Running(RunningRun {
                run_id,
                ends_within: Duration::try_from_secs_f64(ends_within).unwrap_or_default(),
            }));
        }
        let started = Instant::now();
        let run_id = self.run_started(&mut transaction, budget).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(Begun::Claimed(self.claimed(run_id, started, budget)))
    }

    async fn shared(&self, shared_for: Duration) -> Result<Option<OnDemand>, StoreFailed> {
        let mut connection = self.writes.acquire().await.map_err(failed)?;
        let shared = self.shared_by(&mut connection, shared_for).await?;
        drop(connection);
        match shared {
            Some(run_id) => self.answer_of(run_id).await.map(Some),
            None => Ok(None),
        }
    }

    async fn outcome_by_now(&self, run_id: i64) -> Result<RunOutcome, StoreFailed> {
        let outcome: String = sqlx::query_scalar(OUTCOME_BY_NOW)
            .bind(run_id)
            .fetch_one(&self.writes)
            .await
            .map_err(failed)?;
        RunOutcome::named(&outcome).ok_or_else(|| unknown("outcome", &outcome))
    }

    async fn read(&self, claim: &Claim) -> Result<Read, Unread> {
        tokio::time::timeout(claim.left() + READ_GRACE, self.read_within(claim))
            .await
            .unwrap_or_else(|_| {
                Err(Unread::TimedOut(
                    "The read of the ledger did not end within its budget".to_owned(),
                ))
            })
    }

    async fn finish(&self, claim: &Claim, read: &Read) -> Result<Ended, StoreFailed> {
        if read.run_id != claim.run_id {
            return Err(StoreFailed);
        }
        loop {
            if let Some(ended) = self.finish_once(claim, read).await? {
                return Ok(ended);
            }
        }
    }

    fn keep_the_sum(&self, read: Read) -> KeepsTheSum {
        Box::pin(self.sum_writer().keep(read))
    }

    async fn seal_the_day(&self, run_id: i64, within: Duration) {
        self.sum_writer().seal(run_id, within).await;
    }

    async fn not_read(&self, claim: &Claim, unread: &Unread) -> Result<Ended, StoreFailed> {
        let (outcome, reason) = match unread {
            Unread::TimedOut(reason) => (RunOutcome::TimedOut, reason),
            Unread::Busy(reason) | Unread::Failed(reason) => (RunOutcome::Failed, reason),
        };
        let ended = sqlx::query(ENDED_UNREAD)
            .bind(claim.run_id)
            .bind(outcome.name())
            .bind(reason.chars().take(LONGEST_FAILURE).collect::<String>())
            .execute(&self.writes)
            .await
            .map_err(failed)?
            .rows_affected();
        if ended == 1 {
            Ok(self.ended(claim, outcome, ControlResult::Incomplete))
        } else {
            self.metrics.fenced();
            Ok(Ended::Fenced)
        }
    }

    async fn recount(&self, every: Duration) -> Result<(), StoreFailed> {
        if let Some((run, ledger, findings)) = self.kept_ledger(None).await? {
            self.ledger
                .reconciled(ledger.reconciliation(), run.ended_at.into());
            self.metrics.found(&findings);
        }
        let state = sqlx::query_as::<_, StateRow>(STATE)
            .bind(seconds(every))
            .bind(seconds(MISSED_SLOTS_LOOKED_AT))
            .fetch_one(&self.writes)
            .await
            .map_err(failed)?;
        self.metrics.counted(RunsState {
            scheduled_at: state.scheduled_at,
            on_demand_at: state.on_demand_at,
            unverified_seconds: state.unverified_seconds,
            slots_missed: state.slots_missed,
            running: state.running,
        });
        self.metrics.control_counted(
            payout_control::counted(&self.writes)
                .await
                .map_err(failed)?,
        );
        self.metrics.adjustment_requests_counted(
            adjustment_requests::inconsistent(&self.writes)
                .await
                .map_err(failed)?,
        );
        Ok(())
    }

    fn answered(&self, freshness: Freshness, refused: Option<ReadRefused>) {
        self.metrics.asked(freshness, refused);
    }

    async fn kept(&self, before: Option<i64>, limit: i64) -> Result<Vec<KeptRun>, StoreFailed> {
        let rows = sqlx::query_as::<_, RunRow>(RUNS_KEPT)
            .bind(before)
            .bind(limit)
            .fetch_all(&self.writes)
            .await
            .map_err(failed)?;
        self.kept_rows(rows).await
    }

    async fn kept_run(&self, run_id: i64) -> Result<Option<KeptRun>, StoreFailed> {
        let rows = sqlx::query_as::<_, RunRow>(RUN_KEPT)
            .bind(run_id)
            .fetch_all(&self.writes)
            .await
            .map_err(failed)?;
        Ok(self.kept_rows(rows).await?.into_iter().next())
    }
}
