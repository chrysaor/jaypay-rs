use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection, PgPool, Postgres, Transaction, postgres::PgPoolOptions};
use time::OffsetDateTime;
use tracing::{error, warn};

use crate::{
    adapter::metrics::{LedgerGauges, ReconciliationMetrics, RunsState},
    application::{Claim, Ended, MISMATCHES_SHOWN, Read, ReconciliationBooks, StoreFailed, Unread},
    domain::{
        AccountBalanceMismatch, AccountTotal, AccountType, ControlResult, Finding, Invariant,
        KeptRun, LedgerRead, RECONCILIATION_ALGORITHM, ReservedMismatch, RunOutcome, RunReason,
        WalletMismatch,
    },
};

const STATEMENT_ENDED: &str = "57014";
const LONGEST_FAILURE: usize = 1000;
const READ_GRACE: Duration = Duration::from_secs(1);
const MISSED_SLOTS_LOOKED_AT: Duration = Duration::from_secs(60 * 60);
pub const RECONCILIATION_POOL: u32 = 2;
pub const RECONCILIATION_POOL_WAIT: Duration = Duration::from_secs(1);
const RECONCILIATION_APPLICATION: &str = "money-service-reconciliation";

const SWEPT: &str = "\
UPDATE ledger_reconciliation_run SET outcome = 'ABANDONED', result = 'INCOMPLETE', \
  ended_at = clock_timestamp(), failure = 'The run did not end by its deadline' \
WHERE outcome = 'RUNNING' AND deadline_at + make_interval(secs => $1) < clock_timestamp() \
RETURNING reason";

const SLOT_CLAIMED: &str = "\
INSERT INTO ledger_reconciliation_run (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at) \
SELECT 'SCHEDULED', date_bin(make_interval(secs => $1), clock_timestamp(), timestamptz 'epoch'), $2, $3, 'RUNNING', \
  clock_timestamp(), clock_timestamp() + make_interval(secs => $4) \
ON CONFLICT (slot) WHERE reason = 'SCHEDULED' DO NOTHING \
RETURNING run_id";

const STARTED: &str = "\
INSERT INTO ledger_reconciliation_run (reason, algorithm_version, instance, outcome, started_at, deadline_at) \
VALUES ('ON_DEMAND', $1, $2, 'RUNNING', clock_timestamp(), clock_timestamp() + make_interval(secs => $3)) \
RETURNING run_id";

const COMPLETED: &str = "\
UPDATE ledger_reconciliation_run SET outcome = 'COMPLETED', result = $2, read_at = $3, snapshot_xmin = $4, \
  ended_at = clock_timestamp(), entries_counted = $5, lines_counted = $6, wallet_balances = $7, bank_claims = $8 \
WHERE run_id = $1 AND outcome = 'RUNNING' AND clock_timestamp() <= deadline_at";

const WITHIN_THE_DEADLINE: &str = "\
SELECT set_config('statement_timeout', left_ms, true), set_config('idle_in_transaction_session_timeout', left_ms, true) \
FROM (SELECT greatest(1, ceil(extract(epoch FROM deadline_at - clock_timestamp()) * 1000))::bigint::text AS left_ms \
      FROM ledger_reconciliation_run WHERE run_id = $1) run";

const PAST_ITS_DEADLINE: &str =
    "SELECT clock_timestamp() > deadline_at FROM ledger_reconciliation_run WHERE run_id = $1";

const ENDED_UNREAD: &str = "\
UPDATE ledger_reconciliation_run SET outcome = $2, result = 'INCOMPLETE', ended_at = clock_timestamp(), failure = $3 \
WHERE run_id = $1 AND outcome = 'RUNNING'";

const FOUND: &str = "\
INSERT INTO ledger_reconciliation_finding (run_id, invariant, currency, gating, counted, amount, sample) \
VALUES ($1, $2, $3, $4, $5, $6, $7)";

const TOTALLED: &str = "\
INSERT INTO ledger_reconciliation_total (run_id, account_type, currency, total, lines, open_items, oldest_item_age_seconds) \
SELECT $1, * FROM unnest($2::text[], $3::text[], $4::bigint[], $5::bigint[], $6::bigint[], $7::bigint[])";

const RUNS_KEPT: &str = "\
SELECT run_id, reason, slot, algorithm_version, instance, outcome, result, started_at, \
  deadline_at, read_at, snapshot_xmin, ended_at, entries_counted, lines_counted, failure \
FROM ledger_reconciliation_run WHERE $1::bigint IS NULL OR run_id < $1 ORDER BY run_id DESC LIMIT $2";

const RUN_KEPT: &str = "\
SELECT run_id, reason, slot, algorithm_version, instance, outcome, result, started_at, \
  deadline_at, read_at, snapshot_xmin, ended_at, entries_counted, lines_counted, failure \
FROM ledger_reconciliation_run WHERE run_id = $1";

const LATEST_COMPLETED: &str = "\
SELECT run_id, ended_at, entries_counted, lines_counted, wallet_balances::bigint AS wallet_balances, \
  bank_claims::bigint AS bank_claims \
FROM ledger_reconciliation_run WHERE outcome = 'COMPLETED' ORDER BY read_at DESC, run_id DESC LIMIT 1";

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
    WHERE line.account_type IN ('DIRECT_TOP_UP_CLEARING', 'BANK_TRANSFER_CLEARING', 'RECHARGE_SUSPENSE') \
    GROUP BY line.account_type, line.currency, line.account_owner HAVING sum(line.amount) <> 0 \
) open_items GROUP BY account_type, currency";

const WALLETS_DIFFERING: &str = "\
WITH ledger AS ( \
    SELECT account_owner AS membership_id, -sum(amount) AS balance FROM ledger_line \
    WHERE account_type = 'WALLET' GROUP BY account_owner \
), wallets AS ( \
    SELECT membership_id::text AS membership_id, balance FROM wallet \
) \
SELECT coalesce(w.membership_id, l.membership_id) AS membership_id, \
       coalesce(w.balance, 0)::bigint AS wallet_balance, \
       coalesce(l.balance, 0)::bigint AS ledger_balance, \
       count(*) OVER () AS mismatched \
FROM wallets w FULL JOIN ledger l ON l.membership_id = w.membership_id \
WHERE coalesce(w.balance, 0) <> coalesce(l.balance, 0) \
ORDER BY 1 \
LIMIT $1";

const WALLET_BALANCES: &str = "SELECT coalesce(sum(balance), 0)::bigint FROM wallet";

const BANK_CLAIMS: &str = "\
SELECT coalesce(sum(amount), 0)::bigint FROM bank_claim WHERE status IN ('OPEN', 'RECOVERABLE')";

const UNBALANCED_ENTRIES: &str = "\
SELECT count(*) FROM (SELECT entry_key FROM ledger_line GROUP BY entry_key HAVING sum(amount) <> 0) unbalanced";

const ENTRIES: &str = "SELECT count(*) FROM ledger_entry";

const ACCOUNT_BALANCES_DIFFERING: &str = "\
WITH ledger AS ( \
    SELECT account_type, account_owner, currency, -sum(amount) AS balance FROM ledger_line \
    WHERE account_type = ANY($2) GROUP BY account_type, account_owner, currency \
), held AS ( \
    SELECT account_type, account_owner, \
           sum(authorized - captured - released) AS open_holds \
    FROM ledger_hold WHERE status = 'OPEN' AND account_type = ANY($2) \
    GROUP BY account_type, account_owner \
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
) \
SELECT coalesce(r.account_type, h.account_type) AS account_type, \
       coalesce(r.account_owner, h.account_owner) AS account_owner, \
       coalesce(r.currency, 'KRW') AS currency, \
       coalesce(r.booked, 0)::bigint AS booked, \
       coalesce(r.ledger_balance, 0)::bigint AS ledger_balance, \
       coalesce(r.reserved, 0)::bigint AS reserved, \
       coalesce(h.open_holds, 0)::bigint AS open_holds, \
       count(*) OVER () AS mismatched \
FROM rows r FULL JOIN held h \
  ON h.account_type = r.account_type AND h.account_owner = r.account_owner \
 AND r.currency = 'KRW' \
WHERE coalesce(r.booked, 0) <> coalesce(r.ledger_balance, 0) \
   OR coalesce(r.reserved, 0) <> coalesce(h.open_holds, 0) \
ORDER BY 1, 2, 3 \
LIMIT $1";

const RESERVED_DIFFERING: &str = "\
WITH held AS ( \
    SELECT account_owner AS membership_id, \
           sum(authorized - captured - released) AS open_holds \
    FROM ledger_hold WHERE status = 'OPEN' AND account_type = 'WALLET' \
    GROUP BY account_owner \
), wallets AS ( \
    SELECT membership_id::text AS membership_id, reserved FROM wallet \
    WHERE reserved <> 0 \
) \
SELECT coalesce(w.membership_id, h.membership_id) AS membership_id, \
       coalesce(w.reserved, 0)::bigint AS reserved, \
       coalesce(h.open_holds, 0)::bigint AS open_holds, \
       count(*) OVER () AS mismatched \
FROM wallets w FULL JOIN held h ON h.membership_id = w.membership_id \
WHERE coalesce(w.reserved, 0) <> coalesce(h.open_holds, 0) \
ORDER BY length(coalesce(w.membership_id, h.membership_id)), 1 \
LIMIT $1";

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
    membership_id: String,
    wallet_balance: i64,
    ledger_balance: i64,
    mismatched: i64,
}

#[derive(FromRow)]
struct ReservedRow {
    membership_id: String,
    reserved: i64,
    open_holds: i64,
    mismatched: i64,
}

#[derive(FromRow)]
struct AccountBalanceRow {
    account_type: String,
    account_owner: String,
    currency: String,
    booked: i64,
    ledger_balance: i64,
    reserved: i64,
    open_holds: i64,
    mismatched: i64,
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
struct LatestRow {
    run_id: i64,
    ended_at: OffsetDateTime,
    entries_counted: i64,
    wallet_balances: i64,
    bank_claims: i64,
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
        let read = read_ledger(&mut transaction, claim).await;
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

    async fn kept_rows(&self, rows: Vec<RunRow>) -> Result<Vec<KeptRun>, StoreFailed> {
        let ids: Vec<i64> = rows.iter().map(|row| row.run_id).collect();
        let mut findings = self.findings_of(&ids).await?;
        rows.into_iter()
            .map(|row| {
                Ok(KeptRun {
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

    async fn latest_ledger(&self) -> Result<Option<(LedgerRead, OffsetDateTime)>, StoreFailed> {
        let Some(latest) = sqlx::query_as::<_, LatestRow>(LATEST_COMPLETED)
            .fetch_optional(&self.writes)
            .await
            .map_err(failed)?
        else {
            return Ok(None);
        };
        let totals = sqlx::query_as::<_, KeptTotalRow>(
            "SELECT account_type, currency, total::bigint AS total, lines, open_items, oldest_item_age_seconds \
             FROM ledger_reconciliation_total WHERE run_id = $1",
        )
        .bind(latest.run_id)
        .fetch_all(&self.writes)
        .await
        .map_err(failed)?
        .into_iter()
        .map(|row| {
            Ok(AccountTotal {
                account_type: account_type(&row.account_type)?,
                currency: row.currency,
                total: row.total,
                lines: row.lines,
                open_items: row.open_items,
                oldest_item_age_seconds: row.oldest_item_age_seconds,
            })
        })
        .collect::<Result<Vec<_>, StoreFailed>>()?;
        let findings = self
            .findings_of(&[latest.run_id])
            .await?
            .remove(&latest.run_id)
            .unwrap_or_default();
        let counted = |invariant| {
            findings
                .iter()
                .filter(|finding| finding.invariant == invariant)
                .map(|finding| finding.counted)
                .sum::<i64>()
        };
        Ok(Some((
            LedgerRead {
                totals,
                entries: latest.entries_counted,
                wallet_balances: latest.wallet_balances,
                bank_claims: latest.bank_claims,
                unbalanced_entries: counted(Invariant::UnbalancedEntry),
                mismatched_wallet_count: counted(Invariant::WalletDiffers),
                mismatched_wallets: Vec::new(),
                mismatched_account_balance_count: counted(Invariant::AccountBalanceDiffers),
                mismatched_account_balances: Vec::new(),
                mismatched_reserved_count: counted(Invariant::ReservedDiffers),
                mismatched_reserved: Vec::new(),
            },
            latest.ended_at,
        )))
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
) -> Result<Read, Unread> {
    let (snapshot_xmin, read_at, _): (i64, OffsetDateTime, String) = sqlx::query_as(SNAPSHOT_TAKEN)
        .bind(claim.left().as_millis().max(1).to_string())
        .fetch_one(&mut **transaction)
        .await
        .map_err(unread)?;
    let debits = sqlx::query_as::<_, TotalRow>(DEBITS)
        .fetch_all(&mut **transaction)
        .await
        .map_err(unread)?;
    within_budget(transaction, claim).await?;
    let open = sqlx::query_as::<_, OpenRow>(OPEN_ITEMS)
        .fetch_all(&mut **transaction)
        .await
        .map_err(unread)?;
    within_budget(transaction, claim).await?;
    let wallets = sqlx::query_as::<_, WalletRow>(WALLETS_DIFFERING)
        .bind(MISMATCHES_SHOWN)
        .fetch_all(&mut **transaction)
        .await
        .map_err(unread)?;
    let wallet_balances = scalar(transaction, claim, WALLET_BALANCES).await?;
    let bank_claims = scalar(transaction, claim, BANK_CLAIMS).await?;
    let unbalanced_entries = scalar(transaction, claim, UNBALANCED_ENTRIES).await?;
    let entries = scalar(transaction, claim, ENTRIES).await?;
    within_budget(transaction, claim).await?;
    let account_balances = sqlx::query_as::<_, AccountBalanceRow>(ACCOUNT_BALANCES_DIFFERING)
        .bind(MISMATCHES_SHOWN)
        .bind(
            AccountType::WITH_A_BALANCE_ROW
                .iter()
                .map(|kind| kind.name().to_owned())
                .collect::<Vec<_>>(),
        )
        .fetch_all(&mut **transaction)
        .await
        .map_err(unread)?;
    within_budget(transaction, claim).await?;
    let reserved = sqlx::query_as::<_, ReservedRow>(RESERVED_DIFFERING)
        .bind(MISMATCHES_SHOWN)
        .fetch_all(&mut **transaction)
        .await
        .map_err(unread)?;
    let ledger = LedgerRead {
        totals: totals(debits, open).map_err(|StoreFailed| {
            Unread::Failed("A ledger line names an account type nobody knows".to_owned())
        })?,
        entries,
        wallet_balances,
        bank_claims,
        unbalanced_entries,
        mismatched_wallet_count: wallets.first().map_or(0, |row| row.mismatched),
        mismatched_wallets: wallets
            .into_iter()
            .map(|row| WalletMismatch {
                membership_id: row.membership_id,
                wallet_balance: row.wallet_balance,
                ledger_balance: row.ledger_balance,
            })
            .collect(),
        mismatched_account_balance_count: account_balances.first().map_or(0, |row| row.mismatched),
        mismatched_account_balances: account_balances
            .into_iter()
            .map(|row| {
                Ok(AccountBalanceMismatch {
                    account_type: account_type(&row.account_type)?,
                    account_owner: row.account_owner,
                    currency: row.currency,
                    booked: row.booked,
                    ledger_balance: row.ledger_balance,
                    reserved: row.reserved,
                    open_holds: row.open_holds,
                })
            })
            .collect::<Result<Vec<_>, StoreFailed>>()
            .map_err(|StoreFailed| {
                Unread::Failed("A balance row names an account type nobody knows".to_owned())
            })?,
        mismatched_reserved_count: reserved.first().map_or(0, |row| row.mismatched),
        mismatched_reserved: reserved
            .into_iter()
            .map(|row| ReservedMismatch {
                membership_id: row.membership_id,
                reserved: row.reserved,
                open_holds: row.open_holds,
            })
            .collect(),
    };
    Ok(Read {
        ledger,
        read_at,
        snapshot_xmin,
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

fn totals(debits: Vec<TotalRow>, open: Vec<OpenRow>) -> Result<Vec<AccountTotal>, StoreFailed> {
    let mut open: HashMap<(String, String), OpenRow> = open
        .into_iter()
        .map(|row| ((row.account_type.clone(), row.currency.clone()), row))
        .collect();
    debits
        .into_iter()
        .map(|row| {
            let items = open.remove(&(row.account_type.clone(), row.currency.clone()));
            Ok(AccountTotal {
                account_type: account_type(&row.account_type)?,
                currency: row.currency,
                total: row.total,
                lines: row.lines,
                open_items: items.as_ref().map_or(0, |items| items.items),
                oldest_item_age_seconds: items.map(|items| items.oldest),
            })
        })
        .collect()
}

fn account_type(name: &str) -> Result<AccountType, StoreFailed> {
    AccountType::named(name).ok_or_else(|| unknown("account type", name))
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

async fn keep_within_the_deadline(
    transaction: &mut Transaction<'static, Postgres>,
    claim: &Claim,
    read: &Read,
    result: ControlResult,
    findings: &[Finding],
) -> Result<bool, sqlx::Error> {
    sqlx::query(WITHIN_THE_DEADLINE)
        .bind(claim.run_id)
        .execute(&mut **transaction)
        .await?;
    keep_findings(transaction, claim.run_id, findings).await?;
    keep_totals(transaction, claim.run_id, &read.ledger.totals).await?;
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
        .execute(&mut **transaction)
        .await?
        .rows_affected();
    Ok(completed == 1)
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

async fn keep_totals(
    connection: &mut PgConnection,
    run_id: i64,
    totals: &[AccountTotal],
) -> Result<(), sqlx::Error> {
    if totals.is_empty() {
        return Ok(());
    }
    sqlx::query(TOTALLED)
        .bind(run_id)
        .bind(
            totals
                .iter()
                .map(|total| total.account_type.name())
                .collect::<Vec<_>>(),
        )
        .bind(
            totals
                .iter()
                .map(|total| total.currency.clone())
                .collect::<Vec<_>>(),
        )
        .bind(totals.iter().map(|total| total.total).collect::<Vec<_>>())
        .bind(totals.iter().map(|total| total.lines).collect::<Vec<_>>())
        .bind(
            totals
                .iter()
                .map(|total| total.open_items)
                .collect::<Vec<_>>(),
        )
        .bind(
            totals
                .iter()
                .map(|total| total.oldest_item_age_seconds)
                .collect::<Vec<_>>(),
        )
        .execute(&mut *connection)
        .await?;
    Ok(())
}

impl ReconciliationBooks for PgReconciliations {
    async fn sweep(&self, abandoned_after: Duration) -> Result<u64, StoreFailed> {
        let swept: Vec<String> = sqlx::query_scalar(SWEPT)
            .bind(seconds(abandoned_after))
            .fetch_all(&self.writes)
            .await
            .map_err(failed)?;
        for reason in &swept {
            if let Some(reason) = RunReason::named(reason) {
                self.metrics.abandoned(reason);
            }
        }
        Ok(swept.len() as u64)
    }

    async fn claim_slot(
        &self,
        every: Duration,
        budget: Duration,
    ) -> Result<Option<Claim>, StoreFailed> {
        let started = Instant::now();
        let claimed: Option<i64> = sqlx::query_scalar(SLOT_CLAIMED)
            .bind(seconds(every))
            .bind(RECONCILIATION_ALGORITHM)
            .bind(&self.instance)
            .bind(seconds(budget))
            .fetch_optional(&self.writes)
            .await
            .map_err(failed)?;
        Ok(claimed.map(|run_id| Claim {
            run_id,
            reason: RunReason::Scheduled,
            started,
            budget,
        }))
    }

    async fn start(&self, budget: Duration) -> Result<Claim, StoreFailed> {
        let started = Instant::now();
        let run_id: i64 = sqlx::query_scalar(STARTED)
            .bind(RECONCILIATION_ALGORITHM)
            .bind(&self.instance)
            .bind(seconds(budget))
            .fetch_one(&self.writes)
            .await
            .map_err(failed)?;
        Ok(Claim {
            run_id,
            reason: RunReason::OnDemand,
            started,
            budget,
        })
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
        let findings = read.ledger.findings();
        let result = ControlResult::of(&findings, read.ledger.lines());
        let mut transaction = self.writes.begin().await.map_err(failed)?;
        let kept = keep_within_the_deadline(&mut transaction, claim, read, result, &findings).await;
        let failure = match kept {
            Ok(true) => match transaction.commit().await {
                Ok(()) => return Ok(self.ended(claim, RunOutcome::Completed, result)),
                Err(failure) => failure,
            },
            Ok(false) => {
                if let Err(not_rolled_back) = transaction.rollback().await {
                    jaypay_common::database::noted(&not_rolled_back);
                }
                return self.not_read(claim, &late()).await;
            }
            Err(failure) => {
                if let Err(not_rolled_back) = transaction.rollback().await {
                    jaypay_common::database::noted(&not_rolled_back);
                }
                failure
            }
        };
        if !self.past_its_deadline(claim).await? {
            return Err(failed(failure));
        }
        jaypay_common::database::noted(&failure);
        warn!(
            run_id = claim.run_id,
            error = %failure,
            "The result of a reconciliation of the ledger was not kept before the deadline of its run"
        );
        self.not_read(claim, &late()).await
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
        if let Some((ledger, ended_at)) = self.latest_ledger().await? {
            self.ledger
                .reconciled(ledger.reconciliation(), ended_at.into());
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
        Ok(())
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
