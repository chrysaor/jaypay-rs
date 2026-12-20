use std::time::Duration;

use jaypay_common::database::Database;
use sqlx::{Connection, FromRow, PgConnection, Postgres, Transaction};
use time::{Date, OffsetDateTime};
use tracing::{info, warn};

use super::{
    checkpoint::{Failed, TAIL_OF_AN_ORIGINAL, generation_trusted_now},
    repair::{INCARNATION_HELD, RepairTiming},
    sum_verification::{
        Fence, LEDGER_CLOSED_AT_A_CHECKPOINT, lock_of_the_comparison, waited_too_long,
    },
};
use crate::domain::{
    checkpoint::{ALGORITHM_VERSION, Basis, LedgerVector, Recounted},
    steps::RecountRun,
};

const ALONE: &str = "SELECT pg_try_advisory_lock(hashtext('bank_balance_recount'))";
const LET_GO: &str = "SELECT pg_advisory_unlock(hashtext('bank_balance_recount'))";
const RECOUNT: &str = "RECOUNT";

const OPEN_WORK: &str = "\
SELECT work.work_id, work.reason, work.generation_id, work.algorithm_version, work.last_day, \
  work.next_day, \
  (SELECT min(comparison.day) FROM bank_balance_comparison comparison \
    WHERE comparison.day >= work.next_day AND comparison.day <= work.last_day \
      AND comparison.compared_at IS NOT NULL) AS day \
FROM bank_balance_recount_work work \
WHERE work.ended_at IS NULL AND work.generation_id = $1 AND work.algorithm_version = $2 \
ORDER BY work.work_id LIMIT 1";

const DAY: &str = "\
SELECT original.observation_id, original.observed_watermark::text AS watermark, original.cut_off, \
  basis.number, basis.total, basis.tail, first.total AS original_total, basis.original_basis \
FROM bank_balance_comparison comparison \
JOIN bank_balance_observation original ON original.observation_id = comparison.observation_id \
JOIN LATERAL (SELECT number, total, tail, original_basis FROM bank_balance_accepted_basis \
  WHERE day = comparison.day ORDER BY number DESC LIMIT 1) basis ON true \
JOIN bank_balance_accepted_basis first ON first.day = comparison.day AND first.number = 1 \
WHERE comparison.day = $1 AND original.baseline_generation_id = $2 \
  AND original.algorithm_version = $3 AND original.observed_watermark IS NOT NULL";

const UNSETTLED_BEFORE: &str = "\
SELECT EXISTS (SELECT 1 FROM ledger_line line \
  JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
  WHERE entry.recorded_at < $1 AND line.posting_xid IS DISTINCT FROM entry.posting_xid \
    AND NOT EXISTS (SELECT 1 FROM bank_balance_integrity_finding found \
      JOIN bank_balance_integrity_event event ON event.finding_id = found.finding_id \
      WHERE found.line_id = line.line_id AND event.closes))";

const STILL_OWNED: &str = "\
SELECT EXISTS (SELECT 1 FROM bank_balance_recount_work \
    WHERE work_id = $1 AND ended_at IS NULL AND next_day = $2 FOR UPDATE) \
  AND (SELECT coalesce(max(number), 0) FROM bank_balance_accepted_basis WHERE day = $3) = $4";

const REVISED: &str = "\
INSERT INTO bank_balance_comparison_revision (day, number, original_observation_id, \
  recount_work_id, reason, tail, total, changed_from_the_original, changed_from_the_last_accepted, \
  read_xmin, observed_at, original_basis) \
SELECT $1, coalesce(max(number), 0) + 1, $2, $3, $4, $5, $6, $7, $8, $9::text::xid8, $10, $11 \
FROM bank_balance_comparison_revision WHERE day = $1 \
RETURNING revision_id";

const BASIS_RECOUNTED: &str = "\
INSERT INTO bank_balance_accepted_basis (day, number, original_observation_id, total, tail, \
  cut_off, watermark, generation_id, algorithm_version, source, original_basis, read_xmin, \
  revision_id, recount_work_id) \
VALUES ($1, $2, $3, $4, $5, $6, $7::text::xid8, $8, $9, $10, $11, $12::text::xid8, $13, $14)";

const PASSED: &str = "\
UPDATE bank_balance_recount_work SET next_day = $2, \
  days_inspected = days_inspected + $3, days_revised = days_revised + $4, \
  ended_at = CASE WHEN $2 = last_day + 1 THEN now() END, \
  ended_as = CASE WHEN $2 = last_day + 1 THEN 'COVERED' END \
WHERE work_id = $1";

#[derive(FromRow)]
struct WorkRow {
    work_id: i64,
    reason: String,
    generation_id: i64,
    algorithm_version: i32,
    last_day: Date,
    next_day: Date,
    day: Option<Date>,
}

#[derive(FromRow)]
struct DayRow {
    observation_id: i64,
    watermark: String,
    cut_off: OffsetDateTime,
    number: i32,
    total: Vec<i64>,
    tail: Vec<i64>,
    original_total: Vec<i64>,
    original_basis: String,
}

#[derive(FromRow)]
struct ClosedRow {
    openings: i64,
    remittances: i64,
    payouts: i64,
    other: i64,
    recharges_held: i64,
    entries: i64,
    lines: i64,
}

#[derive(FromRow)]
struct TailRow {
    tail: Vec<i64>,
    lines_added_later: Vec<i64>,
    read_xmin: String,
    read_at: OffsetDateTime,
}

struct Read {
    closed: LedgerVector,
    tail: LedgerVector,
    read_xmin: String,
    read_at: OffsetDateTime,
}

enum Counted {
    Complete(Read),
    Incomplete,
}

fn vector(columns: &[i64], what: &str) -> Result<LedgerVector, Failed> {
    LedgerVector::from_columns(columns)
        .ok_or_else(|| Failed(format!("{what} has not seven values")))
}

pub(super) async fn recount(
    database: &Database,
    timing: RepairTiming,
) -> Result<RecountRun, Failed> {
    let mut alone = database.pool().acquire().await?;
    alone.close_on_drop();
    if !sqlx::query_scalar::<_, bool>(ALONE)
        .fetch_one(&mut *alone)
        .await?
    {
        return Ok(RecountRun::AnotherInstance);
    }
    let run = recounted(&mut alone, timing).await;
    if let Err(failure) = sqlx::query(LET_GO).execute(&mut *alone).await {
        warn!(
            error = %failure,
            "Could not give back the lock of the recount of the bank balance, so it is given back when its connection closes"
        );
    }
    run
}

async fn recounted(alone: &mut PgConnection, timing: RepairTiming) -> Result<RecountRun, Failed> {
    let Some(generation_id) = generation_trusted_now(&mut *alone).await? else {
        return Ok(RecountRun::NothingOwed);
    };
    let Some(work): Option<WorkRow> = sqlx::query_as(OPEN_WORK)
        .bind(generation_id)
        .bind(ALGORITHM_VERSION)
        .fetch_optional(&mut *alone)
        .await?
    else {
        return Ok(RecountRun::NothingOwed);
    };
    let Some(day) = work.day else {
        let last = work.last_day.next_day().unwrap_or(work.last_day);
        return passed(alone, timing, &work, last, None).await;
    };
    let row: Option<DayRow> = sqlx::query_as(DAY)
        .bind(day)
        .bind(work.generation_id)
        .bind(work.algorithm_version)
        .fetch_optional(&mut *alone)
        .await?;
    let Some(row) = row.filter(|_| work.algorithm_version == ALGORITHM_VERSION) else {
        warn!(
            work_id = work.work_id,
            %day,
            "A day of a recount of the bank balance has no accepted basis of the generation of the recount, so it is passed and stays a gap"
        );
        return passed(alone, timing, &work, next_of(day, &work), None).await;
    };
    let read = match counted(alone, timing.statements_take_at_most, &row).await {
        Ok(Counted::Complete(read)) => read,
        Ok(Counted::Incomplete) => {
            warn!(
                work_id = work.work_id,
                %day,
                "A line of the ledger dated before this day has no settled finding, so the recount of the bank balance waits here until a person looks"
            );
            return Ok(RecountRun::Waits);
        }
        Err(failure) => {
            warn!(
                work_id = work.work_id,
                %day,
                error = %failure.0,
                "The recount of a day of the bank balance did not finish its read, so the day is read again at the next look"
            );
            return Ok(RecountRun::NotRecorded);
        }
    };
    let accepted = Basis {
        total: vector(&row.total, "the total of the accepted basis")?,
        tail: vector(&row.tail, "the tail of the accepted basis")?,
    };
    let original = vector(&row.original_total, "the total of the original basis")?;
    let recounted = Recounted::of(original, accepted, read.closed, read.tail)
        .ok_or_else(|| Failed(format!("the recount of {day} does not fit in a bigint")))?;
    passed(
        alone,
        timing,
        &work,
        next_of(day, &work),
        Some((day, &row, &read, recounted)),
    )
    .await
}

fn next_of(day: Date, work: &WorkRow) -> Date {
    day.next_day()
        .filter(|next| *next <= work.last_day)
        .unwrap_or_else(|| work.last_day.next_day().unwrap_or(work.last_day))
}

async fn counted(
    alone: &mut PgConnection,
    at_most: Duration,
    row: &DayRow,
) -> Result<Counted, Failed> {
    let mut read = Connection::begin(&mut *alone).await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *read)
        .await?;
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(at_most.as_millis().to_string())
        .execute(&mut *read)
        .await?;
    let closed: ClosedRow = sqlx::query_as(LEDGER_CLOSED_AT_A_CHECKPOINT)
        .bind(row.cut_off)
        .bind(&row.watermark)
        .fetch_one(&mut *read)
        .await?;
    let tail: TailRow = sqlx::query_as(sqlx::AssertSqlSafe(TAIL_OF_AN_ORIGINAL.as_str()))
        .bind(&row.watermark)
        .bind(row.cut_off)
        .fetch_one(&mut *read)
        .await?;
    let unsettled: bool = sqlx::query_scalar(UNSETTLED_BEFORE)
        .bind(row.cut_off)
        .fetch_one(&mut *read)
        .await?;
    read.commit().await?;
    if unsettled || !tail.lines_added_later.is_empty() {
        return Ok(Counted::Incomplete);
    }
    Ok(Counted::Complete(Read {
        closed: vector(
            &[
                closed.openings,
                closed.remittances,
                closed.payouts,
                closed.other,
                closed.recharges_held,
                closed.entries,
                closed.lines,
            ],
            "the closed part of the recount",
        )?,
        tail: vector(&tail.tail, "the tail of the recount")?,
        read_xmin: tail.read_xmin,
        read_at: tail.read_at,
    }))
}

async fn passed(
    alone: &mut PgConnection,
    timing: RepairTiming,
    work: &WorkRow,
    next_day: Date,
    recounted: Option<(Date, &DayRow, &Read, Recounted)>,
) -> Result<RecountRun, Failed> {
    let mut transaction = Connection::begin(&mut *alone).await?;
    match lock_of_the_comparison(
        &mut transaction,
        timing.waits_for_a_comparison_for_at_most,
        timing.statements_take_at_most,
    )
    .await
    {
        Ok(Fence::Ours) => {}
        Ok(Fence::Superseded) => {
            transaction.rollback().await?;
            return Ok(RecountRun::Superseded);
        }
        Err(not_locked) if waited_too_long(&not_locked) => {
            transaction.rollback().await?;
            return Ok(RecountRun::NotRecorded);
        }
        Err(not_locked) => return Err(not_locked.into()),
    }
    sqlx::query(INCARNATION_HELD)
        .execute(&mut *transaction)
        .await?;
    if generation_trusted_now(&mut transaction).await? != Some(work.generation_id) {
        transaction.rollback().await?;
        return Ok(RecountRun::NothingOwed);
    }
    let (day, number) = match &recounted {
        Some((day, row, _, _)) => (*day, row.number),
        None => (work.next_day, 0),
    };
    let owned: bool = if recounted.is_some() {
        sqlx::query_scalar(STILL_OWNED)
            .bind(work.work_id)
            .bind(work.next_day)
            .bind(day)
            .bind(number)
            .fetch_one(&mut *transaction)
            .await?
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM bank_balance_recount_work \
               WHERE work_id = $1 AND ended_at IS NULL AND next_day = $2 FOR UPDATE)",
        )
        .bind(work.work_id)
        .bind(work.next_day)
        .fetch_one(&mut *transaction)
        .await?
    };
    if !owned {
        transaction.rollback().await?;
        return Ok(RecountRun::ReadAgain);
    }
    let run = match recounted {
        Some((day, row, read, recounted)) => {
            basis_written(&mut transaction, work, day, row, read, recounted).await?;
            RecountRun::Inspected {
                revised: recounted.revised.is_some(),
            }
        }
        None if work.day.is_none() => RecountRun::Covered,
        None => RecountRun::NotRevisable,
    };
    let (inspected, revised) = match run {
        RecountRun::Inspected { revised } => (1, i32::from(revised)),
        RecountRun::NotRevisable => (1, 0),
        _ => (0, 0),
    };
    sqlx::query(PASSED)
        .bind(work.work_id)
        .bind(next_day)
        .bind(inspected)
        .bind(revised)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(run)
}

async fn basis_written(
    transaction: &mut Transaction<'_, Postgres>,
    work: &WorkRow,
    day: Date,
    row: &DayRow,
    read: &Read,
    recounted: Recounted,
) -> Result<(), Failed> {
    let revision_id: Option<i64> = match recounted.revised {
        Some(revised) => Some(
            sqlx::query_scalar(REVISED)
                .bind(day)
                .bind(row.observation_id)
                .bind(work.work_id)
                .bind(&work.reason)
                .bind(recounted.basis.tail.columns().to_vec())
                .bind(revised.total.columns().to_vec())
                .bind(revised.changed_from_the_original.columns().to_vec())
                .bind(revised.changed_from_the_last_accepted.columns().to_vec())
                .bind(&read.read_xmin)
                .bind(read.read_at)
                .bind(&row.original_basis)
                .fetch_one(&mut **transaction)
                .await?,
        ),
        None => None,
    };
    let number = row
        .number
        .checked_add(1)
        .ok_or_else(|| Failed(format!("the bases of {day} ran out of numbers")))?;
    sqlx::query(BASIS_RECOUNTED)
        .bind(day)
        .bind(number)
        .bind(row.observation_id)
        .bind(recounted.basis.total.columns().to_vec())
        .bind(recounted.basis.tail.columns().to_vec())
        .bind(row.cut_off)
        .bind(&row.watermark)
        .bind(work.generation_id)
        .bind(work.algorithm_version)
        .bind(RECOUNT)
        .bind(&row.original_basis)
        .bind(&read.read_xmin)
        .bind(revision_id)
        .bind(work.work_id)
        .execute(&mut **transaction)
        .await?;
    match recounted.revised {
        Some(revised) => warn!(
            work_id = work.work_id,
            %day,
            changed_from_the_original = ?revised.changed_from_the_original,
            "A recount of the bank balance changes what the ledger held at the cut-off of this day, so the day is revised; its outcome and differences stay as they are"
        ),
        None => info!(
            work_id = work.work_id,
            %day,
            "A recount of the bank balance keeps the total of this day and accepts the pair it read"
        ),
    }
    Ok(())
}
