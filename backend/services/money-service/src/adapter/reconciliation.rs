use std::{
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant},
};

use jaypay_common::database::Database;
use serde::{Deserialize, Serialize};
use sqlx::{
    FromRow, PgConnection, PgPool, Postgres, Transaction, postgres::PgPoolOptions, types::Json,
};
use time::OffsetDateTime;
use tracing::{error, warn};

use crate::{
    adapter::{
        adjustment_requests,
        metrics::{LedgerGauges, ReconciliationMetrics, RunsState},
        payout_control::{self, Completed},
    },
    application::{
        Begun, Claim, Ended, Freshness, MISMATCHES_SHOWN, OnDemand, PayoutRounds, Read,
        ReadRefused, ReconciliationBooks, RunningRun, StoreFailed, Unread,
    },
    domain::{
        AccountBalanceMismatch, AccountTotal, AccountType, BalanceDifferences, ControlResult,
        Finding, HoldsReserved, Invariant, KeptRun, LedgerRead, MERCHANT_STOP_LIMIT,
        MerchantDifference, Mismatch, Mismatches, RECONCILIATION_ALGORITHM, ReservedMismatch,
        RunOutcome, RunReason, RunScope, Scoped, UnbalancedEntry, UnknownTotal, WalletMismatch,
    },
};

const STATEMENT_ENDED: &str = "57014";
const LONGEST_FAILURE: usize = 1000;
const READ_GRACE: Duration = Duration::from_secs(1);
const MISSED_SLOTS_LOOKED_AT: Duration = Duration::from_secs(60 * 60);
pub const RECONCILIATION_POOL: u32 = 3;
pub const RECONCILIATION_POOL_WAIT: Duration = Duration::from_secs(1);
const RECONCILIATION_APPLICATION: &str = "money-service-reconciliation";

const TO_SWEEP: &str = "\
SELECT EXISTS (SELECT 1 FROM ledger_reconciliation_run \
WHERE outcome = 'RUNNING' AND deadline_at + make_interval(secs => $1) < clock_timestamp())";

const SWEPT: &str = "\
UPDATE ledger_reconciliation_run SET outcome = 'ABANDONED', result = 'INCOMPLETE', \
  ended_at = greatest(clock_timestamp(), started_at), failure = 'The run did not end by its deadline' \
WHERE outcome = 'RUNNING' AND deadline_at + make_interval(secs => $1) < clock_timestamp() \
RETURNING run_id, reason";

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
  SELECT run_id, algorithm_version, observed_incarnation, ended_at FROM ledger_reconciliation_run \
  WHERE outcome = 'COMPLETED' AND ($1::bigint IS NULL OR run_id = $1) \
  ORDER BY read_at DESC, run_id DESC LIMIT 1 \
) newest JOIN payout_control control ON control.incarnation = newest.observed_incarnation \
WHERE newest.algorithm_version = $2 \
  AND newest.ended_at BETWEEN clock_timestamp() - make_interval(secs => $3) AND clock_timestamp() \
  AND NOT EXISTS (SELECT 1 FROM ledger_reconciliation_finding finding \
    WHERE finding.run_id = newest.run_id AND finding.shown IS NULL AND finding.invariant = ANY($4))";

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
  observed_incarnation = $12, observed_revision = $13 \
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
INSERT INTO ledger_reconciliation_finding (run_id, invariant, currency, gating, counted, amount, sample, shown) \
VALUES ($1, $2, $3, $4, $5, $6, $7, $8)";

const SHOWN: &str = "\
SELECT currency, shown FROM ledger_reconciliation_finding \
WHERE run_id = $1 AND invariant = ANY($2) ORDER BY invariant, currency";

const MERCHANTS_DIFFERING: &str = "\
INSERT INTO ledger_reconciliation_merchant_difference (run_id, merchant_id, currency, booked, ledger_balance, reserved, open_holds) \
SELECT $1, * FROM unnest($2::bigint[], $3::text[], $4::bigint[], $5::bigint[], $6::bigint[], $7::bigint[])";

const KEPT_MERCHANTS_DIFFERING: &str = "\
SELECT run_id, merchant_id, currency, booked, ledger_balance, reserved, open_holds \
FROM ledger_reconciliation_merchant_difference WHERE run_id = ANY($1) ORDER BY run_id, currency, merchant_id::text";

const TOTALLED: &str = "\
INSERT INTO ledger_reconciliation_total (run_id, account_type, currency, total, lines, open_items, oldest_item_age_seconds) \
SELECT $1, * FROM unnest($2::text[], $3::text[], $4::bigint[], $5::bigint[], $6::bigint[], $7::bigint[])";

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
  SELECT min(slot) AS first_slot FROM ledger_reconciliation_run WHERE reason = 'SCHEDULED' \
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

const SNAPSHOT_TAKEN: &str = "\
SELECT pg_snapshot_xmin(pg_current_snapshot())::text::bigint, statement_timestamp(), \
  set_config('statement_timeout', $1, true)";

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

const WALLETS_DIFFERING: &str = "\
WITH ledger AS ( \
    SELECT account_owner AS membership_id, currency, -sum(amount) AS balance FROM ledger_line \
    WHERE account_type = 'WALLET' GROUP BY account_owner, currency \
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
ORDER BY c.currency, p.place";

const WALLET_BALANCES: &str = "SELECT coalesce(sum(balance), 0)::bigint FROM wallet";

const BANK_CLAIMS: &str = "\
SELECT coalesce(sum(amount), 0)::bigint FROM bank_claim WHERE status IN ('OPEN', 'RECOVERABLE')";

const UNBALANCED_ENTRIES: &str = "\
WITH unbalanced AS ( \
    SELECT currency, entry_key::text AS entry_key, \
           row_number() OVER (PARTITION BY currency ORDER BY entry_key) AS place \
    FROM ledger_line GROUP BY entry_key, currency HAVING sum(amount) <> 0 \
), counted AS ( \
    SELECT currency, count(*) AS mismatched FROM unbalanced GROUP BY currency \
) \
SELECT c.currency, c.mismatched, u.entry_key \
FROM counted c LEFT JOIN unbalanced u ON u.currency = c.currency AND u.place <= $1 \
ORDER BY c.currency, u.place";

const ENTRIES: &str = "\
WITH empty AS MATERIALIZED ( \
    SELECT entry.entry_key FROM ledger_entry entry \
    WHERE NOT EXISTS (SELECT 1 FROM ledger_line line WHERE line.entry_key = entry.entry_key) \
) \
SELECT (SELECT count(*) FROM ledger_entry) AS entries, \
       (SELECT count(*) FROM empty) AS empty, \
       ARRAY(SELECT entry_key::text FROM empty ORDER BY entry_key LIMIT $1) AS shown";

const ACCOUNT_BALANCES_DIFFERING: &str = "\
WITH ledger AS ( \
    SELECT account_type, account_owner, currency, -sum(amount) AS balance FROM ledger_line \
    WHERE account_type = ANY($2) GROUP BY account_type, account_owner, currency \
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
ORDER BY 1, 2, 12, 5";

const RESERVED_DIFFERING: &str = "\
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
struct TotalRow {
    account_type: String,
    currency: String,
    total: i64,
    lines: i64,
}

#[derive(FromRow)]
struct OpenRow {
    account_type: String,
    currency: String,
    items: i64,
    oldest: i64,
}

#[derive(FromRow)]
struct WalletRow {
    currency: String,
    mismatched: i64,
    membership_id: Option<String>,
    wallet_balance: Option<i64>,
    ledger_balance: Option<i64>,
}

#[derive(FromRow)]
struct ReservedRow {
    currency: String,
    mismatched: i64,
    membership_id: Option<String>,
    reserved: Option<i64>,
    open_holds: Option<i64>,
}

#[derive(FromRow)]
struct AccountBalanceRow {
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
struct UnbalancedRow {
    currency: String,
    mismatched: i64,
    entry_key: Option<String>,
}

#[derive(FromRow)]
struct EntriesRow {
    entries: i64,
    empty: i64,
    shown: Vec<String>,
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

#[derive(FromRow)]
struct ShownRow {
    currency: String,
    shown: Json<Vec<Shown>>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
enum Shown {
    Wallet {
        membership_id: String,
        wallet_balance: i64,
        ledger_balance: i64,
    },
    Reserved {
        membership_id: String,
        reserved: i64,
        open_holds: i64,
    },
    AccountBalance {
        account_type: String,
        account_owner: String,
        booked: i64,
        ledger_balance: i64,
        reserved: i64,
        open_holds: i64,
    },
}

const SHOWN_IN_ROWS: [Invariant; 3] = [
    Invariant::WalletDiffers,
    Invariant::AccountBalanceDiffers,
    Invariant::ReservedDiffers,
];

fn shown_in_rows() -> Vec<String> {
    SHOWN_IN_ROWS
        .iter()
        .map(|invariant| invariant.name().to_owned())
        .collect()
}

fn shown(ledger: &LedgerRead, finding: &Finding) -> Option<Json<Vec<Shown>>> {
    fn of<T: Mismatch>(
        found: &Mismatches<T>,
        currency: &str,
        shown: impl Fn(&T) -> Shown,
    ) -> Option<Json<Vec<Shown>>> {
        let rows = found.shown.iter().filter(|row| row.currency() == currency);
        Some(Json(rows.map(shown).collect()))
    }
    match finding.invariant {
        Invariant::WalletDiffers => of(&ledger.mismatched_wallets, &finding.currency, |row| {
            Shown::Wallet {
                membership_id: row.membership_id.clone(),
                wallet_balance: row.wallet_balance,
                ledger_balance: row.ledger_balance,
            }
        }),
        Invariant::ReservedDiffers => of(&ledger.mismatched_reserved, &finding.currency, |row| {
            Shown::Reserved {
                membership_id: row.membership_id.clone(),
                reserved: row.reserved,
                open_holds: row.open_holds,
            }
        }),
        Invariant::AccountBalanceDiffers => of(
            &ledger.mismatched_account_balances,
            &finding.currency,
            |row| Shown::AccountBalance {
                account_type: row.account_type.clone(),
                account_owner: row.account_owner.clone(),
                booked: row.booked,
                ledger_balance: row.ledger_balance,
                reserved: row.reserved,
                open_holds: row.open_holds,
            },
        ),
        Invariant::DifferenceNotZero
        | Invariant::UnbalancedEntry
        | Invariant::BankClaimsDiffer
        | Invariant::JournalNotZero
        | Invariant::EmptyEntry
        | Invariant::UnknownAccountType => None,
    }
}

fn show(ledger: &mut LedgerRead, currency: &str, row: Shown) {
    let currency = currency.to_owned();
    match row {
        Shown::Wallet {
            membership_id,
            wallet_balance,
            ledger_balance,
        } => ledger.mismatched_wallets.shown.push(WalletMismatch {
            membership_id,
            currency,
            wallet_balance,
            ledger_balance,
        }),
        Shown::Reserved {
            membership_id,
            reserved,
            open_holds,
        } => ledger.mismatched_reserved.shown.push(ReservedMismatch {
            membership_id,
            currency,
            reserved,
            open_holds,
        }),
        Shown::AccountBalance {
            account_type,
            account_owner,
            booked,
            ledger_balance,
            reserved,
            open_holds,
        } => ledger
            .mismatched_account_balances
            .shown
            .push(AccountBalanceMismatch {
                account_type,
                account_owner,
                currency,
                booked,
                ledger_balance,
                reserved,
                open_holds,
            }),
    }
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
struct KeptTotalRow {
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
    ) -> Self {
        Self {
            writes,
            reads,
            instance: instance.to_owned(),
            ledger,
            metrics,
            shown: MISMATCHES_SHOWN,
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

    pub async fn claim_deciding_slot(
        &self,
        every: Duration,
        budget: Duration,
    ) -> Result<Option<Claim>, StoreFailed> {
        self.start_deciding_slot(None, every, budget, false).await
    }

    pub async fn recover_deciding_slot(
        &self,
        previous: i64,
        every: Duration,
        budget: Duration,
    ) -> Result<Option<Claim>, StoreFailed> {
        self.start_deciding_slot(Some(previous), every, budget, false)
            .await
    }

    async fn deciding_transaction(
        &self,
        started: Instant,
        budget: Duration,
    ) -> Result<Option<Transaction<'static, Postgres>>, StoreFailed> {
        let mut tx = self.writes.begin().await.map_err(failed)?;
        let wait = payout_control::WAIT_OF_A_COMMAND.min(budget);
        let initial = wait.saturating_sub(started.elapsed());
        if initial.is_zero() {
            return Ok(None);
        }
        payout_control::wait_at_most(&mut tx, initial.max(Duration::from_millis(1)))
            .await
            .map_err(failed)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-budget'), hashtext($1))")
            .bind(crate::domain::CURRENCY)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        let left = wait.saturating_sub(started.elapsed());
        if left.is_zero()
            || !matches!(
                payout_control::changing(&mut tx, left)
                    .await
                    .map_err(failed)?,
                payout_control::Changing::Held(_)
            )
        {
            return Ok(None);
        }
        let registration = wait.saturating_sub(started.elapsed());
        if registration.is_zero() {
            return Ok(None);
        }
        payout_control::wait_at_most(&mut tx, registration.max(Duration::from_millis(1)))
            .await
            .map_err(failed)?;
        Ok(Some(tx))
    }

    async fn start_deciding_slot(
        &self,
        previous: Option<i64>,
        every: Duration,
        budget: Duration,
        allow_monitoring: bool,
    ) -> Result<Option<Claim>, StoreFailed> {
        let started = Instant::now();
        let Some(mut tx) = self.deciding_transaction(started, budget).await? else {
            return Ok(None);
        };
        let remaining = budget.saturating_sub(started.elapsed());
        if every.is_zero() || remaining.is_zero() {
            return Ok(None);
        }
        let Some(run_id) = sqlx::query_scalar::<_, i64>(SLOT_CLAIMED)
            .bind(seconds(every))
            .bind(RECONCILIATION_ALGORITHM)
            .bind(&self.instance)
            .bind(seconds(remaining))
            .fetch_optional(&mut *tx)
            .await
            .map_err(failed)?
        else {
            return Ok(None);
        };
        let begins_or_succeeds = previous.is_some() || a_round_may_begin(&mut tx).await?;
        let held = sqlx::query(
            "UPDATE payout_control SET deciding_run_id = $1, deciding_incarnation = incarnation,
             deciding_revision = revision + 1, revision = revision + 1, changed_at = clock_timestamp()
             WHERE enforced_since IS NOT NULL AND algorithm_version = $2 AND $4
               AND deciding_run_id IS NOT DISTINCT FROM $3
               AND ($3::bigint IS NULL OR (
                 deciding_incarnation = incarnation AND EXISTS (
                   SELECT 1 FROM ledger_reconciliation_run previous
                   WHERE previous.run_id = $3 AND previous.reason = 'SCHEDULED'
                     AND previous.payout_round_id IS NULL
                     AND (previous.outcome = 'ABANDONED' OR (
                       previous.outcome = 'COMPLETED' AND previous.result = 'PASS'
                       AND previous.scope = 'CLEAN' AND previous.algorithm_version = $2
                       AND previous.observed_incarnation = incarnation
                       AND previous.started_at <= previous.read_at
                       AND previous.read_at <= previous.ended_at
                       AND previous.read_at <= previous.deadline_at
                       AND previous.ended_at <= statement_timestamp()
                       AND deciding_revision <= previous.observed_revision
                       AND previous.observed_revision <= previous.revision_before_publication
                       AND previous.published_revision <= revision
                       AND (previous.deadline_at <= statement_timestamp()
                         OR previous.read_at < statement_timestamp() - make_interval(secs => evidence_max_age_seconds)
                         OR previous.revision_before_publication > deciding_revision
                         OR previous.published_revision < revision)
                     ))
                 )))",
        )
        .bind(run_id)
        .bind(RECONCILIATION_ALGORITHM)
        .bind(previous)
        .bind(begins_or_succeeds)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        let decides_payout_round = held.rows_affected() == 1;
        if !decides_payout_round {
            if !allow_monitoring {
                return Ok(None);
            }
            let monitoring = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (
                   SELECT 1 FROM payout_control c
                   WHERE c.deciding_run_id IS NOT DISTINCT FROM $1 AND (
                       NOT $2 OR c.enforced_since IS NULL OR EXISTS (
                           SELECT 1 FROM ledger_reconciliation_run r
                           WHERE r.run_id = c.deciding_run_id AND r.reason = 'SCHEDULED'
                             AND r.payout_round_id IS NULL
                             AND (r.outcome IN ('FAILED', 'TIMED_OUT')
                               OR (r.outcome = 'COMPLETED' AND r.result IN ('MISMATCH', 'NOT_APPLICABLE')))
                       )
                   )
                 )",
            )
            .bind(previous)
            .bind(begins_or_succeeds)
            .fetch_one(&mut *tx)
            .await
            .map_err(failed)?;
            if !monitoring {
                return Ok(None);
            }
        }
        if started.elapsed() >= budget {
            return Ok(None);
        }
        tx.commit().await.map_err(failed)?;
        Ok(Some(Claim {
            run_id,
            reason: RunReason::Scheduled,
            started,
            budget,
            lift: None,
            decides_payout_round,
        }))
    }
}

async fn next_round(tx: &mut PgConnection) -> Result<Option<i64>, StoreFailed> {
    sqlx::query_scalar(
        "SELECT round_id + 1 FROM payout_usage JOIN payout_total_limit USING (currency)
         WHERE currency = $1 AND incarnation = (SELECT incarnation FROM payout_control)
           AND round_id < 9223372036854775807",
    )
    .bind(crate::domain::CURRENCY)
    .fetch_optional(tx)
    .await
    .map_err(failed)
}

async fn a_round_may_begin(tx: &mut PgConnection) -> Result<bool, StoreFailed> {
    let stopped_by_staff = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM payout_block
                        WHERE scope = 'GLOBAL' AND cause = $1 AND closed_at IS NULL)",
    )
    .bind(payout_control::STAFF)
    .fetch_one(&mut *tx)
    .await
    .map_err(failed)?;
    Ok(!stopped_by_staff && next_round(tx).await?.is_some())
}

impl PayoutRounds for PgReconciliations {
    async fn deciding_owner(&self) -> Result<Option<i64>, StoreFailed> {
        sqlx::query_scalar("SELECT deciding_run_id FROM payout_control")
            .fetch_one(&self.writes)
            .await
            .map_err(failed)
    }

    async fn claim_round_or_monitor(
        &self,
        previous: Option<i64>,
        every: Duration,
        budget: Duration,
    ) -> Result<Option<Claim>, StoreFailed> {
        self.start_deciding_slot(previous, every, budget, true)
            .await
    }

    async fn publish_deciding_round(&self, run_id: i64) -> Result<bool, StoreFailed> {
        let Some(mut tx) = self
            .deciding_transaction(Instant::now(), payout_control::WAIT_OF_A_COMMAND)
            .await?
        else {
            return Ok(false);
        };
        let eligible = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
               SELECT 1 FROM payout_control c
               JOIN ledger_reconciliation_run r ON r.run_id = c.deciding_run_id
               WHERE r.run_id = $1 AND r.reason = 'SCHEDULED' AND r.payout_round_id IS NULL
                 AND r.outcome = 'COMPLETED' AND r.result = 'PASS' AND r.scope = 'CLEAN'
                 AND c.enforced_since IS NOT NULL AND c.algorithm_version = $2
                 AND r.algorithm_version = c.algorithm_version
                 AND c.incarnation = c.deciding_incarnation AND r.observed_incarnation = c.incarnation
                 AND r.observed_revision = c.deciding_revision
                 AND r.revision_before_publication = c.deciding_revision
                 AND r.published_revision = c.revision
                 AND (c.revision = c.deciding_revision OR (
                   c.revision - 1 = c.deciding_revision AND EXISTS (
                     SELECT 1 FROM payout_block_event e JOIN payout_block b USING (block_id)
                     WHERE e.run_id = r.run_id AND e.kind = 'CLOSED' AND b.cause = 'EVIDENCE_GAP'
                       AND e.incarnation = c.incarnation AND e.revision = c.revision)))
                 AND r.started_at <= r.read_at AND r.read_at <= r.ended_at
                 AND r.ended_at <= clock_timestamp() AND clock_timestamp() < r.deadline_at
             )",
        )
        .bind(run_id)
        .bind(RECONCILIATION_ALGORITHM)
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        if !eligible {
            return Ok(false);
        }
        let Some(round) = next_round(&mut tx).await? else {
            return Ok(false);
        };
        sqlx::query("UPDATE payout_usage SET round_id = $2, round_amount = 0 WHERE currency = $1")
            .bind(crate::domain::CURRENCY)
            .bind(round)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        let recorded = sqlx::query(
            "UPDATE ledger_reconciliation_run r SET payout_round_id = $2
             FROM payout_control c WHERE r.run_id = $1 AND r.run_id = c.deciding_run_id
               AND r.payout_round_id IS NULL AND r.ended_at <= clock_timestamp()
               AND clock_timestamp() < r.deadline_at
               AND r.read_at >= clock_timestamp() - make_interval(secs => c.evidence_max_age_seconds)",
        )
        .bind(run_id)
        .bind(round)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        if recorded.rows_affected() != 1 {
            return Ok(false);
        }
        let released = sqlx::query(
            "UPDATE payout_control SET deciding_run_id = NULL, deciding_incarnation = NULL,
             deciding_revision = NULL, revision = revision + 1, changed_at = clock_timestamp()
             WHERE deciding_run_id = $1",
        )
        .bind(run_id)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        if released.rows_affected() != 1 {
            return Ok(false);
        }
        tx.commit().await.map_err(failed)?;
        Ok(true)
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
        let read = read_ledger(&mut transaction, claim, self.shown).await;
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
        run_id: Option<i64>,
        shared_for: Duration,
    ) -> Result<Option<i64>, StoreFailed> {
        sqlx::query_scalar(SHARED_RUN)
            .bind(run_id)
            .bind(RECONCILIATION_ALGORITHM)
            .bind(seconds(shared_for))
            .bind(shown_in_rows())
            .fetch_optional(connection)
            .await
            .map_err(failed)
    }

    async fn answer_of(&self, run_id: i64) -> Result<OnDemand, StoreFailed> {
        let Some((run, mut ledger, findings)) = self.kept_ledger(Some(run_id)).await? else {
            return Err(unknown("run", &run_id.to_string()));
        };
        let rows = sqlx::query_as::<_, ShownRow>(SHOWN)
            .bind(run_id)
            .bind(shown_in_rows())
            .fetch_all(&self.writes)
            .await
            .map_err(failed)?;
        for ShownRow { currency, shown } in rows {
            for row in shown.0 {
                show(&mut ledger, &currency, row);
            }
        }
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
            decides_payout_round: false,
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

async fn read_ledger(
    transaction: &mut Transaction<'static, Postgres>,
    claim: &Claim,
    shown: i64,
) -> Result<Read, Unread> {
    let (snapshot_xmin, read_at, _): (i64, OffsetDateTime, String) = sqlx::query_as(SNAPSHOT_TAKEN)
        .bind(claim.left().as_millis().max(1).to_string())
        .fetch_one(&mut **transaction)
        .await
        .map_err(unread)?;
    let control = payout_control::seen(transaction).await.map_err(unread)?;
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
    let (merchant_differences, account_balances): (Vec<_>, Vec<_>) =
        sqlx::query_as::<_, AccountBalanceRow>(ACCOUNT_BALANCES_DIFFERING)
            .bind(shown)
            .bind(names(AccountType::keeps_a_balance_row))
            .bind(names(|kind| {
                kind.control().holds == HoldsReserved::InTheWallet
            }))
            .bind(names(AccountType::differs_for_one_merchant))
            .bind(i64::try_from(MERCHANT_STOP_LIMIT + 1).unwrap_or(i64::MAX))
            .fetch_all(&mut **transaction)
            .await
            .map_err(unread)?
            .into_iter()
            .partition(|row| row.section == "MERCHANT");
    within_budget(transaction, claim).await?;
    let reserved = sqlx::query_as::<_, ReservedRow>(RESERVED_DIFFERING)
        .bind(shown)
        .fetch_all(&mut **transaction)
        .await
        .map_err(unread)?;
    let (totals, unknown_totals) = totals(with_open_items(debits, open));
    let ledger = LedgerRead {
        totals,
        unknown_totals,
        entries: entries.entries,
        wallet_balances,
        bank_claims,
        empty_entries: entries.empty,
        empty_entries_shown: entries.shown,
        unbalanced_entries: mismatches(unbalanced, |row| {
            (
                row.currency.clone(),
                row.mismatched,
                row.entry_key.map(|entry_key| UnbalancedEntry {
                    entry_key,
                    currency: row.currency,
                }),
            )
        }),
        mismatched_wallets: mismatches(wallets, |row| {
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
        }),
        mismatched_account_balances: mismatches(account_balances, |row| {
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
        }),
        mismatched_reserved: mismatches(reserved, |row| {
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
        }),
        balance_differences: balance_differences(merchant_differences),
    };
    Ok(Read {
        run_id: claim.run_id,
        ledger,
        read_at,
        snapshot_xmin,
        control,
    })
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

fn names(covered: impl Fn(AccountType) -> bool) -> Vec<String> {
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

fn with_open_items(debits: Vec<TotalRow>, open: Vec<OpenRow>) -> Vec<KeptTotalRow> {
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

fn totals(rows: Vec<KeptTotalRow>) -> (Vec<AccountTotal>, Vec<UnknownTotal>) {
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
    keep_findings(transaction, claim.run_id, findings, &read.ledger).await?;
    keep_totals(transaction, claim.run_id, &read.ledger).await?;
    keep_merchants(transaction, claim.run_id, &scoped.merchants).await?;
    sqlx::query(WITHIN_THE_DEADLINE)
        .bind(claim.run_id)
        .execute(&mut **transaction)
        .await?;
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
        Some(control) => payout_control::run_completed(transaction, control, completed).await?,
        None => error!(
            run_id = claim.run_id,
            "The row of the control of the payouts is missing, so the result of a run is kept without a block"
        ),
    }
    Ok(Keeping::Kept)
}

fn late() -> Unread {
    Unread::TimedOut("The result of the run was not kept before its deadline".to_owned())
}

async fn keep_findings(
    connection: &mut PgConnection,
    run_id: i64,
    findings: &[Finding],
    ledger: &LedgerRead,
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
            .bind(shown(ledger, finding))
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
    ledger: &LedgerRead,
) -> Result<(), sqlx::Error> {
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
    async fn sweep(&self, abandoned_after: Duration) -> Result<u64, StoreFailed> {
        let any: bool = sqlx::query_scalar(TO_SWEEP)
            .bind(seconds(abandoned_after))
            .fetch_one(&self.writes)
            .await
            .map_err(failed)?;
        if !any {
            return Ok(0);
        }
        let mut transaction = self.writes.begin().await.map_err(failed)?;
        let Some(control) =
            payout_control::changing(&mut transaction, payout_control::WAIT_OF_A_COMMAND)
                .await
                .map_err(failed)?
                .fenced()
        else {
            warn!("The control of the payouts was not held to mark the runs past their deadline");
            self.metrics.not_kept("sweep");
            return Ok(0);
        };
        let swept: Vec<(i64, String)> = sqlx::query_as(SWEPT)
            .bind(seconds(abandoned_after))
            .fetch_all(&mut *transaction)
            .await
            .map_err(failed)?;
        let reasons: Vec<RunReason> = swept
            .iter()
            .filter_map(|(_, reason)| RunReason::named(reason))
            .collect();
        if control.is_none() && !swept.is_empty() {
            error!(
                "The row of the control of the payouts is missing, so the runs past their deadline are marked without a block"
            );
        }
        for ((run_id, _), reason) in swept.iter().zip(&reasons) {
            if control.is_some() {
                payout_control::run_not_read(&mut transaction, *run_id, *reason)
                    .await
                    .map_err(failed)?;
            }
        }
        transaction.commit().await.map_err(failed)?;
        for reason in reasons {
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
        if let Some(run_id) = self.shared_by(&mut transaction, None, shared_for).await? {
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

    async fn shared(
        &self,
        run_id: Option<i64>,
        shared_for: Duration,
    ) -> Result<Option<OnDemand>, StoreFailed> {
        let mut connection = self.writes.acquire().await.map_err(failed)?;
        let shared = self.shared_by(&mut connection, run_id, shared_for).await?;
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

    async fn not_read(&self, claim: &Claim, unread: &Unread) -> Result<Ended, StoreFailed> {
        let (outcome, reason) = match unread {
            Unread::TimedOut(reason) => (RunOutcome::TimedOut, reason),
            Unread::Busy(reason) | Unread::Failed(reason) => (RunOutcome::Failed, reason),
        };
        let mut transaction = self.writes.begin().await.map_err(failed)?;
        let control = if claim.reason == RunReason::Scheduled {
            let Some(control) =
                payout_control::changing(&mut transaction, payout_control::WAIT_OF_A_COMMAND)
                    .await
                    .map_err(failed)?
                    .fenced()
            else {
                error!(
                    run_id = claim.run_id,
                    "The control of the payouts was not held to end a run that was not read"
                );
                self.metrics.not_kept("not_read");
                return Err(StoreFailed);
            };
            control
        } else {
            None
        };
        let ended = sqlx::query(ENDED_UNREAD)
            .bind(claim.run_id)
            .bind(outcome.name())
            .bind(reason.chars().take(LONGEST_FAILURE).collect::<String>())
            .execute(&mut *transaction)
            .await
            .map_err(failed)?
            .rows_affected();
        if ended == 1 && control.is_some() {
            payout_control::run_not_read(&mut transaction, claim.run_id, claim.reason)
                .await
                .map_err(failed)?;
        }
        transaction.commit().await.map_err(failed)?;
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
