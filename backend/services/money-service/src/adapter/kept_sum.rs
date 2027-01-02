use std::time::{Duration, Instant};

use sqlx::{FromRow, PgConnection, PgPool, Postgres, Transaction};
use tracing::{error, warn};

use super::{
    checkpoint, payout_control,
    reconciliation::{
        ACCOUNT_BALANCES_DIFFERING_FROM_A_SUM, AccountBalanceRow, BANK_CLAIMS, EntriesRow, OpenRow,
        RESERVED_DIFFERING, ReservedRow, Seen, TotalRow, UNBALANCED_ENTRIES_SINCE, UnbalancedRow,
        WALLET_BALANCES, WALLETS_DIFFERING_FROM_A_SUM, WalletRow, account_balances_of,
        differing_bounds, names, reserved_of, summed, totals, unbalanced_of, wallets_of,
        with_open_items,
    },
};
use crate::{
    application::Read,
    domain::{
        AccountType, LedgerRead, Mismatches, RECONCILIATION_ALGORITHM, ReservedMismatch,
        checkpoint::Generation,
        kept_sum::{
            A_SUM_SERVES_AFTER_IT_WAS_CONFIRMED_FOR, BuiltFrom, KeptSum, NextSum, Part, SumRead,
            SumUsed, Totals, came_between,
        },
    },
};

pub(super) const A_SUM_IS_WRITTEN_WITHIN: Duration = Duration::from_secs(60);

const NEWEST: &str = "\
SELECT kept.kept_sum_id, root.kept_sum_id AS root_kept_sum_id, kept.run_id, run.snapshot_xmin, kept.entries, \
  root.incarnation::text AS incarnation, root.system_identifier, root.timeline, root.algorithm_version, \
  NOT EXISTS (SELECT 1 FROM ledger_seal seal \
    WHERE seal.root_kept_sum_id = root.kept_sum_id AND NOT seal.agrees) \
  AND NOT EXISTS (SELECT 1 FROM ledger_reconciliation_run compared \
    WHERE compared.built_on_kept_sum_id = kept.kept_sum_id \
      AND NOT compared.sums_agree) \
  AND NOT EXISTS (SELECT 1 FROM ledger_reconciliation_run whole \
    WHERE whole.run_id > kept.run_id AND whole.built_on_kept_sum_id IS NULL \
      AND whole.result = 'MISMATCH') AS agreed, \
  greatest(root.written_at, (SELECT max(sealed.written_at) FROM ledger_seal seal \
    JOIN ledger_kept_sum sealed ON sealed.kept_sum_id = seal.to_kept_sum_id \
    WHERE seal.root_kept_sum_id = root.kept_sum_id AND seal.agrees)) \
    > clock_timestamp() - make_interval(secs => $1) AS confirmed_lately \
FROM ledger_kept_sum kept \
JOIN ledger_kept_sum root ON root.kept_sum_id = coalesce(kept.root_kept_sum_id, kept.kept_sum_id) \
JOIN ledger_reconciliation_run run ON run.run_id = kept.run_id \
ORDER BY kept.kept_sum_id DESC LIMIT 1";

const TOTALS_OF_A_SUM: &str = "\
SELECT account_type, currency, kept_total::bigint AS total, kept_lines AS lines \
FROM ledger_reconciliation_total WHERE run_id = $1 AND kept_lines > 0";

const LINES_SINCE: &str = "\
SELECT account_type, currency, \
  coalesce(sum(amount) FILTER (WHERE posting_xid < $2::text::xid8), 0)::bigint AS total, \
  count(*) FILTER (WHERE posting_xid < $2::text::xid8) AS lines, \
  coalesce(sum(amount) FILTER (WHERE posting_xid >= $2::text::xid8), 0)::bigint AS tail_total, \
  count(*) FILTER (WHERE posting_xid >= $2::text::xid8) AS tail_lines \
FROM ledger_line WHERE posting_xid >= $1::text::xid8 GROUP BY account_type, currency";

const LINES_BALANCE_BETWEEN: &str = "\
SELECT count(*) = 0 FROM (SELECT FROM ledger_line \
  WHERE posting_xid >= $1::text::xid8 AND ($2::text IS NULL OR posting_xid < $2::text::xid8) \
  GROUP BY entry_key, currency HAVING sum(amount) <> 0) AS half";

const ENTRIES_FROM: &str = "SELECT count(*) FROM ledger_entry WHERE posting_xid >= $1::text::xid8";

const ENTRIES_SINCE: &str = "\
WITH came AS MATERIALIZED ( \
  SELECT entry_key FROM ledger_entry WHERE posting_xid >= $2::text::xid8 \
), empty AS MATERIALIZED ( \
  SELECT came.entry_key FROM came \
  WHERE NOT EXISTS (SELECT 1 FROM ledger_line line WHERE line.entry_key = came.entry_key) \
) \
SELECT (SELECT count(*) FROM came) AS entries, (SELECT count(*) FROM empty) AS empty, \
  ARRAY(SELECT entry_key::text FROM empty ORDER BY entry_key LIMIT $1) AS shown";

const OPEN_ITEMS_FROM_A_SUM: &str = concat!(
    "SELECT account_type, currency, count(*) AS items, \
       greatest(floor(extract(epoch FROM now() - min(opened_at))), 0)::bigint AS oldest \
     FROM (",
    summed!("$1", "$2"),
    ") accounts WHERE total <> 0 GROUP BY account_type, currency"
);

const A_WALLET_THAT_CHANGED_DIFFERS: &str = "\
WITH came AS MATERIALIZED ( \
  SELECT account_owner::text AS account_owner, currency, sum(amount) AS total, \
    CASE WHEN account_owner ~ '^[1-9][0-9]{0,17}$' THEN account_owner::bigint END AS membership_id \
  FROM ledger_line WHERE account_type = 'WALLET' AND posting_xid >= $1::text::xid8 \
  GROUP BY account_owner, currency \
) \
SELECT EXISTS (SELECT 1 FROM came \
  LEFT JOIN ledger_account_sum kept ON kept.account_type = 'WALLET' \
    AND kept.account_owner = came.account_owner AND kept.currency = came.currency \
  LEFT JOIN wallet ON wallet.membership_id = came.membership_id AND wallet.currency = came.currency \
  WHERE coalesce(wallet.balance, 0) <> -(came.total + coalesce(kept.total, 0)))";

const AN_ACCOUNT_BELOW_THE_SUM_IS_NOT_ITS_LEDGER: &str = "\
SELECT EXISTS (SELECT 1 \
  FROM unnest($1::text[], $2::text[], $3::text[]) AS named (account_type, account_owner, currency) \
  LEFT JOIN ledger_account_sum kept ON kept.account_type = named.account_type \
    AND kept.account_owner = named.account_owner AND kept.currency = named.currency \
  WHERE coalesce(kept.total, 0) <> (SELECT coalesce(sum(line.amount), 0) FROM ledger_line line \
    WHERE line.account_type = named.account_type AND line.account_owner = named.account_owner \
      AND line.currency = named.currency \
      AND (line.posting_xid IS NULL OR line.posting_xid < $4::text::xid8)))";

const ONE_WRITES_A_SUM_AT_A_TIME: &str =
    "SELECT pg_try_advisory_xact_lock(hashtext('ledger-sums'))";

const NEXT_ENDS_WITHIN_AND_IS_PLANNED_FOR_ITS_VALUES: &str = "\
SELECT set_config('statement_timeout', $1, true), set_config('plan_cache_mode', 'force_custom_plan', true)";

const NEWEST_IS_STILL: &str =
    "SELECT max(kept_sum_id) IS NOT DISTINCT FROM $1 FROM ledger_kept_sum";

const ROOT_WRITTEN: &str = "\
INSERT INTO ledger_kept_sum (entries, run_id, incarnation, system_identifier, timeline, algorithm_version) \
VALUES ($1, $2, $3::text::uuid, $4, $5, $6)";

const MOVED: &str = "\
INSERT INTO ledger_kept_sum (entries, run_id, built_on_kept_sum_id, root_kept_sum_id) \
VALUES ($1, $2, $3, $4) ON CONFLICT (built_on_kept_sum_id) DO NOTHING";

const ACCOUNTS_EMPTIED: &str = "DELETE FROM ledger_account_sum";

const ACCOUNTS_FILLED: &str = "\
INSERT INTO ledger_account_sum (account_type, account_owner, currency, total, opened_at) \
SELECT line.account_type, line.account_owner, line.currency, sum(line.amount), min(entry.recorded_at) \
FROM ledger_line line JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
WHERE line.account_type = ANY($2) AND (line.posting_xid IS NULL OR line.posting_xid < $1::text::xid8) \
GROUP BY line.account_type, line.account_owner, line.currency HAVING sum(line.amount) <> 0";

const ACCOUNTS_MOVED: &str = "\
MERGE INTO ledger_account_sum kept USING ( \
  SELECT line.account_type::text AS account_type, line.account_owner::text AS account_owner, \
    line.currency::text AS currency, sum(line.amount) AS total, min(entry.recorded_at) AS opened_at \
  FROM ledger_line line JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
  WHERE line.account_type = ANY($3) \
    AND line.posting_xid >= $1::text::xid8 AND line.posting_xid < $2::text::xid8 \
  GROUP BY line.account_type, line.account_owner, line.currency \
) came ON kept.account_type = came.account_type AND kept.account_owner = came.account_owner \
  AND kept.currency = came.currency \
WHEN MATCHED AND kept.total + came.total = 0 THEN DELETE \
WHEN MATCHED THEN UPDATE SET total = kept.total + came.total, \
  opened_at = least(kept.opened_at, came.opened_at) \
WHEN NOT MATCHED AND came.total <> 0 THEN \
  INSERT (account_type, account_owner, currency, total, opened_at) \
  VALUES (came.account_type, came.account_owner, came.currency, came.total, came.opened_at)";

const DOES_NOT_AGREE: &str = "\
INSERT INTO ledger_seal (root_kept_sum_id, from_kept_sum_id, to_kept_sum_id, business_date, checked_by, agrees, \
  lines_recounted, entries_recounted, run_id) \
VALUES ($1, $1, $2, $3, 'FULL_READING', false, $4, $5, $6)";

const BOUNDARY_NOW: &str = "SELECT pg_snapshot_xmin(pg_current_snapshot())::text::bigint";

const DAY_TO_SEAL: &str = "\
SELECT today FROM (SELECT (clock_timestamp() AT TIME ZONE $2)::date AS today) clock \
WHERE NOT EXISTS (SELECT 1 FROM ledger_seal \
  WHERE root_kept_sum_id = $1 AND business_date = today AND checked_by = 'DAY_RECOUNT' AND agrees)";

const SEALED_LAST: &str = "\
SELECT kept.kept_sum_id, kept.run_id, kept.entries, run.snapshot_xmin \
FROM ledger_kept_sum kept JOIN ledger_reconciliation_run run ON run.run_id = kept.run_id \
WHERE kept.kept_sum_id = coalesce((SELECT max(to_kept_sum_id) FROM ledger_seal \
  WHERE root_kept_sum_id = $1 AND checked_by = 'DAY_RECOUNT' AND agrees), $1)";

const LINES_OF_THE_ENTRIES_BETWEEN: &str = "\
SELECT line.account_type, line.currency, sum(line.amount)::bigint AS total, count(*) AS lines \
FROM ledger_entry entry JOIN ledger_line line ON line.entry_key = entry.entry_key \
WHERE entry.posting_xid >= $1::text::xid8 AND entry.posting_xid < $2::text::xid8 \
  AND line.posting_xid < $2::text::xid8 \
GROUP BY line.account_type, line.currency";

const ENTRIES_BETWEEN: &str = "\
SELECT count(*) FROM ledger_entry \
WHERE posting_xid >= $1::text::xid8 AND posting_xid < $2::text::xid8";

const ACCOUNTS_ADD_UP_TO_THE_SUM: &str = "\
SELECT NOT EXISTS (SELECT 1 FROM ( \
    SELECT account_type, currency, sum(total) AS total FROM ledger_account_sum GROUP BY account_type, currency \
  ) accounts FULL JOIN ( \
    SELECT account_type, currency, kept_total AS total FROM ledger_reconciliation_total \
    WHERE run_id = $1 AND account_type = ANY($2) \
  ) kept USING (account_type, currency) \
  WHERE coalesce(accounts.total, 0) <> coalesce(kept.total, 0))";

const SEALED: &str = "\
INSERT INTO ledger_seal (root_kept_sum_id, from_kept_sum_id, to_kept_sum_id, business_date, checked_by, agrees, \
  lines_recounted, entries_recounted, run_id) \
VALUES ($1, $2, $3, $4, 'DAY_RECOUNT', $5, $6, $7, $8) \
ON CONFLICT (root_kept_sum_id, business_date, checked_by) WHERE agrees DO NOTHING";

#[derive(FromRow)]
struct SealedLastRow {
    kept_sum_id: i64,
    run_id: i64,
    entries: i64,
    snapshot_xmin: i64,
}

#[derive(FromRow)]
struct NewestRow {
    kept_sum_id: i64,
    root_kept_sum_id: i64,
    run_id: i64,
    snapshot_xmin: i64,
    entries: i64,
    incarnation: String,
    system_identifier: Option<String>,
    timeline: Option<i64>,
    algorithm_version: i32,
    agreed: bool,
    confirmed_lately: bool,
}

#[derive(FromRow)]
struct SinceRow {
    account_type: String,
    currency: String,
    total: i64,
    lines: i64,
    tail_total: i64,
    tail_lines: i64,
}

#[derive(Debug)]
pub(super) enum NotSummed {
    Database(sqlx::Error),
    OutOfRange,
}

impl From<sqlx::Error> for NotSummed {
    fn from(failure: sqlx::Error) -> Self {
        Self::Database(failure)
    }
}

impl std::fmt::Display for NotSummed {
    fn fmt(&self, text: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(failure) => failure.fmt(text),
            Self::OutOfRange => text.write_str("a sum left the range of its type"),
        }
    }
}

struct InTime<'a> {
    transaction: &'a mut Transaction<'static, Postgres>,
    until: Instant,
}

impl InTime<'_> {
    async fn next(&mut self) -> Result<&mut PgConnection, sqlx::Error> {
        let left = self.until.saturating_duration_since(Instant::now());
        next_ends_within(self.transaction, left).await?;
        Ok(&mut **self.transaction)
    }

    async fn counted(&mut self, sql: &'static str, from: &str) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(sql)
            .bind(from)
            .fetch_one(self.next().await?)
            .await
    }

    async fn totals_of(&mut self, run_id: i64) -> Result<Totals, sqlx::Error> {
        let rows = sqlx::query_as(TOTALS_OF_A_SUM)
            .bind(run_id)
            .fetch_all(self.next().await?)
            .await?;
        Ok(by_account(rows))
    }

    async fn lines_balance(&mut self, from: &str, to: Option<&str>) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(LINES_BALANCE_BETWEEN)
            .bind(from)
            .bind(to)
            .fetch_one(self.next().await?)
            .await
    }
}

fn by_account(rows: Vec<TotalRow>) -> Totals {
    rows.into_iter()
        .map(|row| {
            (
                (row.account_type, row.currency),
                Part {
                    total: row.total,
                    lines: row.lines,
                },
            )
        })
        .collect()
}

async fn next_ends_within(
    connection: &mut PgConnection,
    left: Duration,
) -> Result<(), sqlx::Error> {
    sqlx::query(NEXT_ENDS_WITHIN_AND_IS_PLANNED_FOR_ITS_VALUES)
        .bind(left.as_millis().max(1).to_string())
        .execute(connection)
        .await
        .map(drop)
}

fn kept_by_account() -> Vec<String> {
    names(|kind| {
        let control = kind.control();
        kind == AccountType::Wallet || kind.keeps_a_balance_row() || control.open_items
    })
}

async fn newest(connection: &mut PgConnection) -> Result<Option<KeptSum>, sqlx::Error> {
    let row = sqlx::query_as::<_, NewestRow>(NEWEST)
        .bind(A_SUM_SERVES_AFTER_IT_WAS_CONFIRMED_FOR.as_secs_f64())
        .fetch_optional(connection)
        .await?;
    Ok(row.map(|row| KeptSum {
        kept_sum_id: row.kept_sum_id,
        root_kept_sum_id: row.root_kept_sum_id,
        run_id: row.run_id,
        boundary: row.snapshot_xmin,
        entries: row.entries,
        built_in: Generation {
            incarnation: row.incarnation,
            system_identifier: row.system_identifier,
            timeline: row.timeline,
        },
        algorithm_version: row.algorithm_version,
        agreed: row.agreed,
        confirmed_lately: row.confirmed_lately,
    }))
}

pub(super) enum Asked {
    NoSumServes,
    Read(Box<LedgerRead>, SumUsed),
    TheSumIsNotTheLedger(SumUsed),
}

pub(super) async fn asked(
    transaction: &mut Transaction<'static, Postgres>,
    seen: &Seen,
    shown: i64,
    within: Duration,
) -> Result<Asked, NotSummed> {
    let Some(control) = seen.control else {
        return Ok(Asked::NoSumServes);
    };
    let mut reading = InTime {
        transaction,
        until: Instant::now() + within,
    };
    let newest = newest(reading.next().await?).await?;
    let here =
        checkpoint::generation_here(reading.next().await?, control.incarnation.to_string()).await?;
    let Some(kept) = newest.filter(|kept| kept.serves(&here, seen.snapshot_xmin)) else {
        return Ok(Asked::NoSumServes);
    };
    let came = came_since(&mut reading, &kept, seen.snapshot_xmin).await?;
    let entries = entries_since(&mut reading, &kept, shown).await?;
    let outside = outside_the_ledger(&mut reading, shown).await?;
    let mut used = SumUsed {
        kept_sum_id: kept.kept_sum_id,
        root_kept_sum_id: kept.root_kept_sum_id,
        increment_lines: came.increment_lines,
        tail_lines: came.tail_lines,
        differs_from_the_ledger_in: None,
    };
    let ledger =
        read_from_a_sum(&mut reading, outside, &kept, came.visible, entries, shown).await?;
    let differs_in = if ledger.wallets_differ_in_total_and_none_by_itself() {
        Some("the wallets of the sum and their total")
    } else if an_account_is_not_its_ledger(&mut reading, &kept, &ledger).await? {
        Some("the ledger of an account")
    } else {
        None
    };
    let Some(differs_in) = differs_in else {
        return Ok(Asked::Read(Box::new(ledger), used));
    };
    error!(
        kept_sum_id = kept.kept_sum_id,
        differs_in,
        summed = ?ledger.parts(),
        summed_counts = ?counts(&ledger),
        "The kept sum of the ledger is not what the ledger holds, so the whole ledger is read and the sum is thrown away"
    );
    used.differs_from_the_ledger_in = Some(vec![differs_in]);
    Ok(Asked::TheSumIsNotTheLedger(used))
}

async fn an_account_is_not_its_ledger(
    reading: &mut InTime<'_>,
    kept: &KeptSum,
    ledger: &LedgerRead,
) -> Result<bool, sqlx::Error> {
    let named = ledger.accounts_that_differ();
    if named.is_empty() {
        return Ok(false);
    }
    let mut kinds = Vec::with_capacity(named.len());
    let mut owners = Vec::with_capacity(named.len());
    let mut currencies = Vec::with_capacity(named.len());
    for (kind, owner, currency) in named {
        kinds.push(kind);
        owners.push(owner);
        currencies.push(currency);
    }
    sqlx::query_scalar(AN_ACCOUNT_BELOW_THE_SUM_IS_NOT_ITS_LEDGER)
        .bind(kinds)
        .bind(owners)
        .bind(currencies)
        .bind(kept.boundary.to_string())
        .fetch_one(reading.next().await?)
        .await
}

struct OutsideTheLedger {
    wallet_balances: i64,
    bank_claims: i64,
    mismatched_reserved: Mismatches<ReservedMismatch>,
}

impl OutsideTheLedger {
    fn of(ledger: &LedgerRead) -> Self {
        Self {
            wallet_balances: ledger.wallet_balances,
            bank_claims: ledger.bank_claims,
            mismatched_reserved: ledger.mismatched_reserved.clone(),
        }
    }
}

async fn outside_the_ledger(
    reading: &mut InTime<'_>,
    shown: i64,
) -> Result<OutsideTheLedger, sqlx::Error> {
    let wallet_balances = sqlx::query_scalar(WALLET_BALANCES)
        .fetch_one(reading.next().await?)
        .await?;
    let bank_claims = sqlx::query_scalar(BANK_CLAIMS)
        .fetch_one(reading.next().await?)
        .await?;
    let reserved = sqlx::query_as::<_, ReservedRow>(RESERVED_DIFFERING)
        .bind(shown)
        .fetch_all(reading.next().await?)
        .await?;
    Ok(OutsideTheLedger {
        wallet_balances,
        bank_claims,
        mismatched_reserved: reserved_of(reserved),
    })
}

pub(super) async fn beside_the_whole_reading(
    transaction: &mut Transaction<'static, Postgres>,
    read: &Read,
    shown: i64,
    within: Duration,
) -> Result<SumRead, NotSummed> {
    let Some(control) = read.control else {
        return Ok(SumRead::default());
    };
    let mut reading = InTime {
        transaction,
        until: Instant::now() + within,
    };
    let newest = newest(reading.next().await?).await?;
    let here =
        checkpoint::generation_here(reading.next().await?, control.incarnation.to_string()).await?;
    match &newest {
        Some(kept) if kept.serves(&here, read.snapshot_xmin) => {
            compared(&mut reading, read, kept, shown).await
        }
        _ => {
            root_of(
                &mut reading,
                read,
                newest.map(|kept| kept.kept_sum_id),
                here,
            )
            .await
        }
    }
}

async fn root_of(
    reading: &mut InTime<'_>,
    read: &Read,
    newest_seen: Option<i64>,
    here: Generation,
) -> Result<SumRead, NotSummed> {
    let boundary = read.snapshot_xmin.to_string();
    if !read.ledger.journal_is_clean() || !reading.lines_balance(&boundary, None).await? {
        return Ok(SumRead::default());
    }
    let mut totals = read.ledger.parts();
    for tail in since(reading, &boundary, &boundary).await? {
        let part = totals
            .entry((tail.account_type, tail.currency))
            .or_default();
        *part = part
            .without(Part {
                total: tail.tail_total,
                lines: tail.tail_lines,
            })
            .ok_or(NotSummed::OutOfRange)?;
    }
    let entries = read.ledger.entries - reading.counted(ENTRIES_FROM, &boundary).await?;
    Ok(SumRead {
        used: None,
        next: Some(NextSum {
            from: BuiltFrom::TheWholeLedger(here),
            newest_seen,
            entries,
            totals,
        }),
    })
}

async fn since(
    reading: &mut InTime<'_>,
    from: &str,
    boundary: &str,
) -> Result<Vec<SinceRow>, sqlx::Error> {
    sqlx::query_as(LINES_SINCE)
        .bind(from)
        .bind(boundary)
        .fetch_all(reading.next().await?)
        .await
}

struct CameSince {
    moved: Totals,
    visible: Totals,
    increment_lines: i64,
    tail_lines: i64,
}

async fn came_since(
    reading: &mut InTime<'_>,
    kept: &KeptSum,
    boundary: i64,
) -> Result<CameSince, NotSummed> {
    let from = kept.boundary.to_string();
    let mut moved = reading.totals_of(kept.run_id).await?;
    let mut visible = moved.clone();
    let (mut increment_lines, mut tail_lines) = (0, 0);
    for row in since(reading, &from, &boundary.to_string()).await? {
        let came = Part {
            total: row.total,
            lines: row.lines,
        };
        let tail = Part {
            total: row.tail_total,
            lines: row.tail_lines,
        };
        increment_lines += came.lines;
        tail_lines += tail.lines;
        let account = (row.account_type, row.currency);
        let before = moved.get(&account).copied().unwrap_or_default();
        let after = before.and(came).ok_or(NotSummed::OutOfRange)?;
        visible.insert(
            account.clone(),
            after.and(tail).ok_or(NotSummed::OutOfRange)?,
        );
        if after.lines > 0 {
            moved.insert(account, after);
        }
    }
    Ok(CameSince {
        moved,
        visible,
        increment_lines,
        tail_lines,
    })
}

async fn entries_since(
    reading: &mut InTime<'_>,
    kept: &KeptSum,
    shown: i64,
) -> Result<EntriesRow, sqlx::Error> {
    sqlx::query_as(ENTRIES_SINCE)
        .bind(shown)
        .bind(kept.boundary.to_string())
        .fetch_one(reading.next().await?)
        .await
}

async fn compared(
    reading: &mut InTime<'_>,
    read: &Read,
    kept: &KeptSum,
    shown: i64,
) -> Result<SumRead, NotSummed> {
    let from = kept.boundary.to_string();
    let boundary = read.snapshot_xmin.to_string();
    let CameSince {
        moved,
        visible,
        increment_lines,
        tail_lines,
    } = came_since(reading, kept, read.snapshot_xmin).await?;
    let entries_since = entries_since(reading, kept, shown).await?;
    let in_the_tail = reading.counted(ENTRIES_FROM, &boundary).await?;
    let outside = OutsideTheLedger::of(&read.ledger);
    let from_a_sum = read_from_a_sum(reading, outside, kept, visible, entries_since, shown).await?;
    let differs_in = read.ledger.differs_in(&from_a_sum);
    if !differs_in.is_empty() {
        error!(
            run_id = read.run_id,
            kept_sum_id = kept.kept_sum_id,
            differs_in = ?differs_in,
            whole = ?read.ledger.parts(),
            summed = ?from_a_sum.parts(),
            whole_counts = ?counts(&read.ledger),
            summed_counts = ?counts(&from_a_sum),
            "The kept sum of the ledger and the whole ledger do not give the same reading, so the sum is thrown away"
        );
    }
    let moves = differs_in.is_empty()
        && read.ledger.journal_is_clean()
        && kept.boundary < read.snapshot_xmin
        && reading.lines_balance(&from, Some(&boundary)).await?;
    let next = moves.then(|| NextSum {
        from: BuiltFrom::TheSumBefore {
            kept_sum_id: kept.kept_sum_id,
            root_kept_sum_id: kept.root_kept_sum_id,
            boundary: kept.boundary,
        },
        newest_seen: Some(kept.kept_sum_id),
        entries: from_a_sum.entries - in_the_tail,
        totals: moved,
    });
    Ok(SumRead {
        used: Some(SumUsed {
            kept_sum_id: kept.kept_sum_id,
            root_kept_sum_id: kept.root_kept_sum_id,
            increment_lines,
            tail_lines,
            differs_from_the_ledger_in: Some(differs_in),
        }),
        next,
    })
}

fn counts(ledger: &LedgerRead) -> [(&'static str, i64); 7] {
    [
        ("entries", ledger.entries),
        ("entries without lines", ledger.empty_entries),
        ("unbalanced entries", ledger.unbalanced_entries.count()),
        ("wallets", ledger.mismatched_wallets.count()),
        (
            "account balances",
            ledger.mismatched_account_balances.count(),
        ),
        (
            "balances of merchants",
            ledger.balance_differences.of_merchants,
        ),
        (
            "open items",
            ledger.totals.iter().map(|total| total.open_items).sum(),
        ),
    ]
}

async fn read_from_a_sum(
    reading: &mut InTime<'_>,
    outside: OutsideTheLedger,
    kept: &KeptSum,
    visible: Totals,
    entries: EntriesRow,
    shown: i64,
) -> Result<LedgerRead, NotSummed> {
    let from = kept.boundary.to_string();
    let open = sqlx::query_as::<_, OpenRow>(OPEN_ITEMS_FROM_A_SUM)
        .bind(names(|kind| kind.control().open_items))
        .bind(&from)
        .fetch_all(reading.next().await?)
        .await?;
    let in_wallets: i128 = visible
        .iter()
        .filter(|((kind, _), _)| kind == AccountType::Wallet.name())
        .map(|(_, part)| i128::from(part.total))
        .sum();
    let some_wallet_differs = in_wallets != -i128::from(outside.wallet_balances)
        || sqlx::query_scalar(A_WALLET_THAT_CHANGED_DIFFERS)
            .bind(&from)
            .fetch_one(reading.next().await?)
            .await?;
    let wallets = if some_wallet_differs {
        sqlx::query_as::<_, WalletRow>(WALLETS_DIFFERING_FROM_A_SUM)
            .bind(shown)
            .bind(vec![AccountType::Wallet.name()])
            .bind(&from)
            .fetch_all(reading.next().await?)
            .await?
    } else {
        Vec::new()
    };
    let unbalanced = sqlx::query_as::<_, UnbalancedRow>(UNBALANCED_ENTRIES_SINCE)
        .bind(shown)
        .bind(&from)
        .fetch_all(reading.next().await?)
        .await?;
    let bounds = differing_bounds();
    let balances = sqlx::query_as::<_, AccountBalanceRow>(ACCOUNT_BALANCES_DIFFERING_FROM_A_SUM)
        .bind(shown)
        .bind(bounds.with_a_balance_row)
        .bind(bounds.held_in_the_wallet)
        .bind(bounds.of_one_merchant)
        .bind(bounds.merchants_listed)
        .bind(&from)
        .fetch_all(reading.next().await?)
        .await?;
    let (mismatched_account_balances, balance_differences) = account_balances_of(balances);
    let (totals, unknown_totals) = totals(with_open_items(
        visible
            .into_iter()
            .map(|((account_type, currency), part)| TotalRow {
                account_type,
                currency,
                total: part.total,
                lines: part.lines,
            })
            .collect(),
        open,
    ));
    Ok(LedgerRead {
        totals,
        unknown_totals,
        entries: kept
            .entries
            .checked_add(entries.entries)
            .ok_or(NotSummed::OutOfRange)?,
        wallet_balances: outside.wallet_balances,
        bank_claims: outside.bank_claims,
        empty_entries: entries.empty,
        empty_entries_shown: entries.shown,
        unbalanced_entries: unbalanced_of(unbalanced),
        mismatched_wallets: wallets_of(wallets),
        mismatched_account_balances,
        mismatched_reserved: outside.mismatched_reserved,
        balance_differences,
    })
}

async fn sum_that_serves(sealing: &mut InTime<'_>) -> Result<Option<KeptSum>, sqlx::Error> {
    let Some(head) = newest(sealing.next().await?).await? else {
        return Ok(None);
    };
    let Some(control) = payout_control::seen(sealing.next().await?).await? else {
        return Ok(None);
    };
    let here =
        checkpoint::generation_here(sealing.next().await?, control.incarnation.to_string()).await?;
    let boundary = sqlx::query_scalar(BOUNDARY_NOW)
        .fetch_one(sealing.next().await?)
        .await?;
    Ok(head.serves(&here, boundary).then_some(head))
}

struct Recounted {
    kept: Option<Totals>,
    totals: Totals,
    entries: i64,
    differs_in: Vec<&'static str>,
}

async fn recounted(
    sealing: &mut InTime<'_>,
    from: &SealedLastRow,
    head: &KeptSum,
) -> Result<Recounted, sqlx::Error> {
    let boundary = head.boundary.to_string();
    let before = sealing.totals_of(from.run_id).await?;
    let after = sealing.totals_of(head.run_id).await?;
    let kept = came_between(&before, &after);
    let totals = by_account(
        sqlx::query_as(LINES_OF_THE_ENTRIES_BETWEEN)
            .bind(from.snapshot_xmin.to_string())
            .bind(&boundary)
            .fetch_all(sealing.next().await?)
            .await?,
    );
    let entries: i64 = sqlx::query_scalar(ENTRIES_BETWEEN)
        .bind(from.snapshot_xmin.to_string())
        .bind(&boundary)
        .fetch_one(sealing.next().await?)
        .await?;
    let accounts: bool = sqlx::query_scalar(ACCOUNTS_ADD_UP_TO_THE_SUM)
        .bind(head.run_id)
        .bind(kept_by_account())
        .fetch_one(sealing.next().await?)
        .await?;
    let wallets = sqlx::query_as::<_, WalletRow>(WALLETS_DIFFERING_FROM_A_SUM)
        .bind(0_i64)
        .bind(vec![AccountType::Wallet.name()])
        .bind(&boundary)
        .fetch_all(sealing.next().await?)
        .await?
        .is_empty();
    let differs_in = [
        ("totals of the day", kept.as_ref() == Some(&totals)),
        ("entries of the day", head.entries - from.entries == entries),
        ("accounts", accounts),
        ("wallets", wallets),
    ]
    .into_iter()
    .filter_map(|(part, agrees)| (!agrees).then_some(part))
    .collect();
    Ok(Recounted {
        kept,
        totals,
        entries,
        differs_in,
    })
}

pub(super) struct SumWriter {
    pub writes: PgPool,
    pub business_zone: jaypay_business_zone::BusinessZone,
    #[cfg(feature = "failpoints")]
    pub failpoints: std::sync::Arc<crate::failpoints::FailPointRegistry>,
}

impl SumWriter {
    pub async fn keep(self, read: Read) {
        let Some(sum) = &read.sum else {
            return;
        };
        let not_the_ledger = sum
            .used
            .as_ref()
            .filter(|used| used.agrees() == Some(false));
        if let Some(used) = not_the_ledger
            && let Err(failure) = self.throw_away(&read, used).await
        {
            warn!(
                run_id = read.run_id,
                kept_sum_id = used.kept_sum_id,
                error = %failure,
                "That a kept sum of the ledger does not agree was not written as a seal, so only its run says it"
            );
        }
        if let Some(next) = &sum.next
            && let Err(failure) = self.write(&read, next).await
        {
            jaypay_common::database::noted(&failure);
            warn!(
                run_id = read.run_id,
                error = %failure,
                "The kept sum of the ledger was not moved, so the next reading adds more to the one before"
            );
        }
    }

    pub async fn seal(&self, run_id: i64, within: Duration) {
        if let Err(failure) = self.sealed(run_id, within).await {
            if let NotSummed::Database(failure) = &failure {
                jaypay_common::database::noted(failure);
            }
            warn!(
                run_id,
                error = %failure,
                "The day of the ledger was not sealed, so the next scheduled reading tries again"
            );
        }
    }

    async fn sealed(&self, run_id: i64, within: Duration) -> Result<(), NotSummed> {
        let until = Instant::now() + within;
        let mut transaction = self.writes.begin().await?;
        sqlx::query("SET LOCAL lock_timeout = 0")
            .execute(&mut *transaction)
            .await?;
        let mut sealing = InTime {
            transaction: &mut transaction,
            until,
        };
        if self.sealed_in(&mut sealing, run_id).await? {
            transaction.commit().await?;
        } else {
            transaction.rollback().await?;
        }
        Ok(())
    }

    async fn sealed_in(&self, sealing: &mut InTime<'_>, run_id: i64) -> Result<bool, NotSummed> {
        let alone: bool = sqlx::query_scalar(ONE_WRITES_A_SUM_AT_A_TIME)
            .fetch_one(sealing.next().await?)
            .await?;
        if !alone {
            return Ok(false);
        }
        let Some(head) = sum_that_serves(sealing).await? else {
            return Ok(false);
        };
        let due: Option<time::Date> = sqlx::query_scalar(DAY_TO_SEAL)
            .bind(head.root_kept_sum_id)
            .bind(self.business_zone.name())
            .fetch_optional(sealing.next().await?)
            .await?;
        let Some(day) = due else {
            return Ok(false);
        };
        let from: SealedLastRow = sqlx::query_as(SEALED_LAST)
            .bind(head.root_kept_sum_id)
            .fetch_one(sealing.next().await?)
            .await?;
        let recounted = recounted(sealing, &from, &head).await?;
        if !recounted.differs_in.is_empty() {
            error!(
                run_id,
                from_kept_sum_id = from.kept_sum_id,
                to_kept_sum_id = head.kept_sum_id,
                differs_in = ?recounted.differs_in,
                kept = ?recounted.kept,
                recounted = ?recounted.totals,
                kept_entries = head.entries - from.entries,
                recounted_entries = recounted.entries,
                "The kept sum of the ledger does not pass its seal, so the sum is thrown away"
            );
        }
        let written = sqlx::query(SEALED)
            .bind(head.root_kept_sum_id)
            .bind(from.kept_sum_id)
            .bind(head.kept_sum_id)
            .bind(day)
            .bind(recounted.differs_in.is_empty())
            .bind(
                recounted
                    .totals
                    .values()
                    .map(|part| part.lines)
                    .sum::<i64>(),
            )
            .bind(recounted.entries)
            .bind(run_id)
            .execute(sealing.next().await?)
            .await?;
        Ok(written.rows_affected() == 1)
    }

    async fn throw_away(&self, read: &Read, used: &SumUsed) -> Result<(), sqlx::Error> {
        sqlx::query(DOES_NOT_AGREE)
            .bind(used.root_kept_sum_id)
            .bind(used.kept_sum_id)
            .bind(self.business_zone.day_of(read.read_at))
            .bind(read.ledger.lines())
            .bind(read.ledger.entries)
            .bind(read.run_id)
            .execute(&self.writes)
            .await
            .map(drop)
    }

    async fn write(&self, read: &Read, next: &NextSum) -> Result<(), sqlx::Error> {
        let until = Instant::now() + A_SUM_IS_WRITTEN_WITHIN;
        let mut transaction = self.writes.begin().await?;
        sqlx::query("SET LOCAL lock_timeout = 0")
            .execute(&mut *transaction)
            .await?;
        let mut writing = InTime {
            transaction: &mut transaction,
            until,
        };
        let alone: bool = sqlx::query_scalar(ONE_WRITES_A_SUM_AT_A_TIME)
            .fetch_one(writing.next().await?)
            .await?;
        if !alone {
            return transaction.rollback().await;
        }
        let unchanged: bool = sqlx::query_scalar(NEWEST_IS_STILL)
            .bind(next.newest_seen)
            .fetch_one(writing.next().await?)
            .await?;
        if !unchanged || !self.row_written(&mut writing, read, next).await? {
            return transaction.rollback().await;
        }
        failpoint_in!(self.failpoints, SUM_AFTER_ITS_ROW);
        self.accounts_written(&mut writing, read, next).await?;
        failpoint_in!(self.failpoints, SUM_BEFORE_COMMIT);
        transaction.commit().await
    }

    async fn row_written(
        &self,
        writing: &mut InTime<'_>,
        read: &Read,
        next: &NextSum,
    ) -> Result<bool, sqlx::Error> {
        let row = match &next.from {
            BuiltFrom::TheWholeLedger(here) => sqlx::query(ROOT_WRITTEN)
                .bind(next.entries)
                .bind(read.run_id)
                .bind(&here.incarnation)
                .bind(&here.system_identifier)
                .bind(here.timeline)
                .bind(RECONCILIATION_ALGORITHM),
            BuiltFrom::TheSumBefore {
                kept_sum_id,
                root_kept_sum_id,
                ..
            } => sqlx::query(MOVED)
                .bind(next.entries)
                .bind(read.run_id)
                .bind(kept_sum_id)
                .bind(root_kept_sum_id),
        };
        Ok(row.execute(writing.next().await?).await?.rows_affected() == 1)
    }

    async fn accounts_written(
        &self,
        writing: &mut InTime<'_>,
        read: &Read,
        next: &NextSum,
    ) -> Result<(), sqlx::Error> {
        let to = read.snapshot_xmin.to_string();
        match &next.from {
            BuiltFrom::TheWholeLedger(_) => {
                sqlx::query(ACCOUNTS_EMPTIED)
                    .execute(writing.next().await?)
                    .await?;
                failpoint_in!(self.failpoints, SUM_AFTER_ITS_ACCOUNTS_ARE_EMPTIED);
                sqlx::query(ACCOUNTS_FILLED)
                    .bind(&to)
                    .bind(kept_by_account())
                    .execute(writing.next().await?)
                    .await?;
            }
            BuiltFrom::TheSumBefore { boundary, .. } => {
                sqlx::query(ACCOUNTS_MOVED)
                    .bind(boundary.to_string())
                    .bind(&to)
                    .bind(kept_by_account())
                    .execute(writing.next().await?)
                    .await?;
            }
        }
        Ok(())
    }
}
