use std::time::{Duration, Instant};

use sqlx::{Connection, FromRow, PgConnection, Postgres, Transaction};
use time::{Date, OffsetDateTime};
use tracing::{error, info, warn};

use super::{
    checkpoint::{Failed, FoundBy, TAIL_OF_AN_ORIGINAL, findings_kept, generation_trusted_now},
    checkpoint_state,
};
use crate::domain::checkpoint::{ALGORITHM_VERSION, Basis, LateEntryCheck, LedgerVector, Revised};

pub const LATE_ENTRY: &str = "LATE_ENTRY";
const ABANDONED_HISTORY: &str = "ABANDONED_HISTORY";

#[derive(Clone, Copy, Debug)]
pub struct RevisionTiming {
    pub checks_at_once: u32,
    pub days_at_once: u32,
    pub for_at_most: Duration,
}

#[derive(Clone, Copy)]
pub(super) struct Budget {
    started: Instant,
    timing: RevisionTiming,
    statements_for_at_most: Duration,
}

impl Budget {
    pub(super) fn from_now(timing: RevisionTiming, statements_for_at_most: Duration) -> Self {
        Self {
            started: Instant::now(),
            timing,
            statements_for_at_most,
        }
    }

    fn left(&self) -> Option<Duration> {
        self.timing
            .for_at_most
            .checked_sub(self.started.elapsed())
            .filter(|left| !left.is_zero())
    }

    async fn within<'c>(
        &self,
        connection: &'c mut PgConnection,
    ) -> Result<Option<(Transaction<'c, Postgres>, Deadline)>, Failed> {
        if self.left().is_none() {
            return Ok(None);
        }
        Ok(Some((
            Connection::begin(connection).await?,
            Deadline::At(self.started + self.timing.for_at_most),
        )))
    }

    async fn restored(&self, connection: &mut PgConnection) -> Result<(), Failed> {
        statements_take_at_most(connection, self.statements_for_at_most).await
    }
}

#[derive(Clone, Copy)]
pub(super) enum Deadline {
    OfTheReads,
    At(Instant),
}

impl Deadline {
    async fn next_statement(self, connection: &mut PgConnection) -> Result<(), Failed> {
        let Self::At(at) = self else {
            return Ok(());
        };
        let left = at.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Failed("the batch ran out of its time".to_owned()));
        }
        statements_take_at_most(connection, left).await
    }
}

async fn statements_take_at_most(
    connection: &mut PgConnection,
    limit: Duration,
) -> Result<(), Failed> {
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(format!("{}ms", limit.as_millis().max(1)))
        .execute(connection)
        .await?;
    Ok(())
}

fn out_of_budget(item: &str, failure: &Failed) {
    warn!(
        item,
        error = %failure.0,
        "An item of the revision of the bank balance did not finish within what was left of its batch, so the batch keeps what it finished and the item runs first at the next look"
    );
}

const ORIGINALS: &str = "\
SELECT original.observation_id, comparison.day, original.observed_watermark::text AS watermark, \
  original.cut_off, original.tail, original.reference \
FROM bank_balance_comparison comparison \
JOIN bank_balance_observation original ON original.observation_id = comparison.observation_id \
WHERE comparison.compared_at IS NOT NULL AND original.observed_watermark IS NOT NULL \
  AND original.baseline_generation_id = $1 AND original.algorithm_version = $2";

#[derive(FromRow)]
struct OriginalRow {
    observation_id: i64,
    watermark: String,
    cut_off: OffsetDateTime,
    tail: Option<Vec<i64>>,
}

#[derive(FromRow)]
struct TailRow {
    tail: Vec<i64>,
    earliest_recorded_at: Option<OffsetDateTime>,
    lines_added_later: Vec<i64>,
    read_xmin: String,
    read_at: OffsetDateTime,
}

fn vector(columns: &[i64], what: &str) -> Result<LedgerVector, Failed> {
    LedgerVector::from_columns(columns)
        .ok_or_else(|| Failed(format!("{what} has not seven values")))
}

async fn tail_now(
    connection: &mut PgConnection,
    deadline: Deadline,
    watermark: &str,
    cut_off: OffsetDateTime,
) -> Result<TailRow, Failed> {
    deadline.next_statement(connection).await?;
    Ok(
        sqlx::query_as(sqlx::AssertSqlSafe(TAIL_OF_AN_ORIGINAL.as_str()))
            .bind(watermark)
            .bind(cut_off)
            .fetch_one(connection)
            .await?,
    )
}

async fn latest_cut_off_of_the_chain(
    connection: &mut PgConnection,
    deadline: Deadline,
    generation_id: i64,
    observation_id: i64,
    including_it: bool,
) -> Result<Option<OriginalRow>, Failed> {
    deadline.next_statement(connection).await?;
    let before = if including_it { "<=" } else { "<" };
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT observation_id, watermark, cut_off, tail FROM ({ORIGINALS}) chain \
         WHERE observation_id {before} $3 ORDER BY cut_off DESC, observation_id DESC LIMIT 1"
    )))
    .bind(generation_id)
    .bind(ALGORITHM_VERSION)
    .bind(observation_id)
    .fetch_optional(connection)
    .await?)
}

async fn checked(
    connection: &mut PgConnection,
    deadline: Deadline,
    generation_id: i64,
    observation_id: i64,
) -> Result<LateEntryCheck, Failed> {
    let next_base =
        latest_cut_off_of_the_chain(connection, deadline, generation_id, observation_id, true)
            .await?
            .ok_or_else(|| Failed(format!("original {observation_id} is not in its chain")))?;
    let Some(base) =
        latest_cut_off_of_the_chain(connection, deadline, generation_id, observation_id, false)
            .await?
    else {
        deadline.next_statement(connection).await?;
        sqlx::query(
            "INSERT INTO bank_balance_late_entry_check (observation_id, next_base_observation_id, \
               generation_id, algorithm_version, result, read_xmin, read_at) \
             VALUES ($1, $2, $3, $4, $5, pg_snapshot_xmin(pg_current_snapshot()), statement_timestamp())",
        )
        .bind(observation_id)
        .bind(next_base.observation_id)
        .bind(generation_id)
        .bind(ALGORITHM_VERSION)
        .bind(LateEntryCheck::First.name())
        .execute(connection)
        .await?;
        return Ok(LateEntryCheck::First);
    };
    deadline.next_statement(connection).await?;
    let seen_last: Option<Vec<i64>> = sqlx::query_scalar(
        "SELECT tail_seen FROM bank_balance_late_entry_check WHERE base_observation_id = $1 \
         ORDER BY check_id DESC LIMIT 1",
    )
    .bind(base.observation_id)
    .fetch_optional(&mut *connection)
    .await?;
    let before = match seen_last.or(base.tail) {
        Some(columns) => vector(&columns, "the tail before the check")?,
        None => {
            return Err(Failed(format!(
                "original {} has no tail",
                base.observation_id
            )));
        }
    };
    let now = tail_now(connection, deadline, &base.watermark, base.cut_off).await?;
    let result = LateEntryCheck::of(before, vector(&now.tail, "the tail of the check")?);
    deadline.next_statement(connection).await?;
    let check_id: i64 = sqlx::query_scalar(
        "INSERT INTO bank_balance_late_entry_check (observation_id, base_observation_id, \
           next_base_observation_id, generation_id, algorithm_version, result, tail_seen, \
           earliest_recorded_at, read_xmin, read_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9::text::xid8, $10) RETURNING check_id",
    )
    .bind(observation_id)
    .bind(base.observation_id)
    .bind(next_base.observation_id)
    .bind(generation_id)
    .bind(ALGORITHM_VERSION)
    .bind(result.name())
    .bind(&now.tail)
    .bind(now.earliest_recorded_at)
    .bind(&now.read_xmin)
    .bind(now.read_at)
    .fetch_one(&mut *connection)
    .await?;
    if result == LateEntryCheck::LateEntry {
        deadline.next_statement(connection).await?;
        let (first_day, last_day): (Date, Date) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "INSERT INTO bank_balance_revision_work (check_id, generation_id, algorithm_version, \
               reason, first_day, last_day, next_day) \
             SELECT $3, $1, $2, $5, first_one.day, last_one.day, first_one.day \
             FROM (SELECT min(day) AS day FROM ({ORIGINALS}) chain WHERE cut_off > $4) first_one, \
               (SELECT max(day) AS day FROM bank_balance_comparison WHERE compared_at IS NOT NULL) last_one \
             RETURNING first_day, last_day"
        )))
        .bind(generation_id)
        .bind(ALGORITHM_VERSION)
        .bind(check_id)
        .bind(now.earliest_recorded_at)
        .bind(LATE_ENTRY)
        .fetch_one(connection)
        .await?;
        warn!(
            observation_id,
            base = base.observation_id,
            %first_day,
            %last_day,
            "Entries dated before the cut-off of a completed day of the bank balance became visible after it, so the days from the first one they can change are revised"
        );
    }
    Ok(result)
}

#[derive(FromRow)]
struct CompletedRow {
    baseline_generation_id: Option<i64>,
    algorithm_version: i32,
    revisable: bool,
}

pub(super) async fn checked_at_completion(
    connection: &mut PgConnection,
    observation_id: i64,
) -> Result<Option<LateEntryCheck>, Failed> {
    let original: CompletedRow = sqlx::query_as(
        "SELECT baseline_generation_id, algorithm_version, \
           baseline_generation_id IS NOT NULL AND observed_watermark IS NOT NULL AS revisable \
         FROM bank_balance_observation WHERE observation_id = $1",
    )
    .bind(observation_id)
    .fetch_one(&mut *connection)
    .await?;
    let Some(generation_id) = original
        .baseline_generation_id
        .filter(|_| original.revisable)
    else {
        return Ok(None);
    };
    if original.algorithm_version != ALGORITHM_VERSION {
        return Ok(None);
    }
    let missing: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS (SELECT 1 FROM ({ORIGINALS}) chain WHERE chain.observation_id < $3 \
           AND NOT EXISTS (SELECT 1 FROM bank_balance_late_entry_check late \
             WHERE late.observation_id = chain.observation_id))"
    )))
    .bind(generation_id)
    .bind(ALGORITHM_VERSION)
    .bind(observation_id)
    .fetch_one(&mut *connection)
    .await?;
    if missing {
        info!(
            observation_id,
            "An earlier day of the bank balance has no check of late entries yet, so this one is checked after it by the revision worker"
        );
        return Ok(None);
    }
    checked(
        connection,
        Deadline::OfTheReads,
        generation_id,
        observation_id,
    )
    .await
    .map(Some)
}

pub(super) async fn checks_caught_up(
    connection: &mut PgConnection,
    budget: Budget,
) -> Result<u32, Failed> {
    let Some(generation_id) = generation_trusted_now(connection).await? else {
        return Ok(0);
    };
    let mut checked_now = 0;
    while checked_now < budget.timing.checks_at_once {
        let found = if checked_now == 0 {
            next_checked(connection, Deadline::OfTheReads, generation_id).await?
        } else {
            let Some((mut item, deadline)) = budget.within(connection).await? else {
                break;
            };
            match next_checked(&mut item, deadline, generation_id).await {
                Ok(found) => {
                    item.commit().await?;
                    found
                }
                Err(failure) => {
                    item.rollback().await?;
                    out_of_budget("CHECK_LATE_ENTRIES", &failure);
                    break;
                }
            }
        };
        if !found {
            break;
        }
        checked_now += 1;
    }
    budget.restored(connection).await?;
    still_the_generation(connection, generation_id).await?;
    Ok(checked_now)
}

async fn next_checked(
    connection: &mut PgConnection,
    deadline: Deadline,
    generation_id: i64,
) -> Result<bool, Failed> {
    deadline.next_statement(connection).await?;
    let next: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT chain.observation_id FROM ({ORIGINALS}) chain \
         WHERE NOT EXISTS (SELECT 1 FROM bank_balance_late_entry_check late \
           WHERE late.observation_id = chain.observation_id) \
         ORDER BY chain.observation_id LIMIT 1"
    )))
    .bind(generation_id)
    .bind(ALGORITHM_VERSION)
    .fetch_optional(&mut *connection)
    .await?;
    let Some(observation_id) = next else {
        return Ok(false);
    };
    checked(connection, deadline, generation_id, observation_id).await?;
    Ok(true)
}

async fn still_the_generation(
    connection: &mut PgConnection,
    generation_id: i64,
) -> Result<(), Failed> {
    match generation_trusted_now(connection).await? {
        Some(now) if now == generation_id => Ok(()),
        now => Err(Failed(format!(
            "the generation of the checkpoint moved from {generation_id} to {now:?} during the batch"
        ))),
    }
}

#[derive(FromRow)]
struct WorkRow {
    work_id: i64,
    reason: String,
    last_day: Date,
    next_day: Date,
}

#[derive(FromRow)]
struct DayRow {
    observation_id: Option<i64>,
    watermark: Option<String>,
    cut_off: Option<OffsetDateTime>,
    of_the_chain: bool,
}

#[derive(FromRow)]
struct BasisRow {
    number: i32,
    total: Vec<i64>,
    tail: Vec<i64>,
    original_total: Vec<i64>,
    original_basis: String,
    generation_id: i64,
    algorithm_version: i32,
}

const ACCEPTED_BASIS: &str = "\
SELECT latest.number, latest.total, latest.tail, original.total AS original_total, \
  latest.original_basis, latest.generation_id, latest.algorithm_version \
FROM bank_balance_accepted_basis latest \
JOIN bank_balance_accepted_basis original ON original.day = latest.day AND original.number = 1 \
WHERE latest.day = $1 ORDER BY latest.number DESC LIMIT 1";

const SET_ASIDE_WITHOUT_A_BASIS: &str = "\
SELECT work.work_id, comparison.day FROM bank_balance_revision_work work \
JOIN bank_balance_comparison comparison ON comparison.day = (SELECT min(due.day) \
  FROM bank_balance_comparison due WHERE due.day >= work.next_day AND due.day <= work.last_day \
    AND due.compared_at IS NOT NULL) \
JOIN bank_balance_observation original ON original.observation_id = comparison.observation_id \
WHERE work.ended_at IS NULL AND work.generation_id = $1 AND work.algorithm_version = $2 \
  AND original.baseline_generation_id = $1 AND original.observed_watermark IS NOT NULL \
  AND NOT EXISTS (SELECT 1 FROM bank_balance_accepted_basis basis \
    WHERE basis.day = comparison.day AND basis.number = 1) \
ORDER BY work.work_id";

const DEFERRED_BEFORE: &str = "\
(EXISTS (SELECT 1 FROM bank_balance_integrity_finding found \
  JOIN ledger_entry entry ON entry.entry_key = found.entry_key \
  WHERE entry.recorded_at < original.cut_off \
    AND NOT EXISTS (SELECT 1 FROM bank_balance_integrity_event event \
      WHERE event.finding_id = found.finding_id AND event.closes)) \
 OR EXISTS (SELECT 1 FROM bank_balance_recount_work recount \
  WHERE recount.ended_at IS NULL AND comparison.day >= recount.next_day \
    AND comparison.day <= recount.last_day))";

enum Day {
    Inspected { revised: bool },
    Deferred,
    WithoutBasis,
}

pub(super) async fn days_revised(
    connection: &mut PgConnection,
    budget: Budget,
) -> Result<u32, Failed> {
    let timing = budget.timing;
    let Some(generation_id) = generation_trusted_now(connection).await? else {
        return Ok(0);
    };
    let set_aside: Vec<(i64, Date)> = sqlx::query_as(SET_ASIDE_WITHOUT_A_BASIS)
        .bind(generation_id)
        .bind(ALGORITHM_VERSION)
        .fetch_all(&mut *connection)
        .await?;
    for (work_id, day) in set_aside {
        error!(
            work_id,
            %day,
            "A day of the bank balance the chain completed has no accepted basis number 1, so its late work is set aside there and stays open until the basis is written again"
        );
    }
    let work: Option<WorkRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT work.work_id, work.reason, work.last_day, work.next_day \
         FROM bank_balance_revision_work work \
         WHERE work.ended_at IS NULL AND work.generation_id = $1 AND work.algorithm_version = $2 \
           AND NOT EXISTS (SELECT 1 FROM bank_balance_comparison comparison \
             JOIN bank_balance_observation original ON original.observation_id = comparison.observation_id \
             WHERE comparison.day = (SELECT min(due.day) FROM bank_balance_comparison due \
               WHERE due.day >= work.next_day AND due.day <= work.last_day AND due.compared_at IS NOT NULL) \
               AND original.baseline_generation_id = $1 AND original.observed_watermark IS NOT NULL \
               AND ({DEFERRED_BEFORE} OR NOT EXISTS (SELECT 1 FROM bank_balance_accepted_basis basis \
                 WHERE basis.day = comparison.day AND basis.number = 1))) \
         ORDER BY work.work_id LIMIT 1"
    )))
    .bind(generation_id)
    .bind(ALGORITHM_VERSION)
    .fetch_optional(&mut *connection)
    .await?;
    let Some(work) = work else {
        return Ok(0);
    };
    let days: Vec<Date> = sqlx::query_scalar(
        "SELECT day FROM bank_balance_comparison \
         WHERE day >= $1 AND day <= $2 AND compared_at IS NOT NULL ORDER BY day LIMIT $3",
    )
    .bind(work.next_day)
    .bind(work.last_day)
    .bind(i64::from(timing.days_at_once))
    .fetch_all(&mut *connection)
    .await?;
    let mut inspected: i32 = 0;
    let mut revised: i32 = 0;
    let mut stopped_at = None;
    for (index, day) in days.iter().enumerate() {
        let outcome = if index == 0 {
            day_revised(connection, Deadline::OfTheReads, generation_id, &work, *day).await?
        } else {
            let Some((mut item, deadline)) = budget.within(connection).await? else {
                stopped_at = Some(*day);
                break;
            };
            match day_revised(&mut item, deadline, generation_id, &work, *day).await {
                Ok(outcome) => {
                    item.commit().await?;
                    outcome
                }
                Err(failure) => {
                    item.rollback().await?;
                    out_of_budget("REVISE_DAYS", &failure);
                    stopped_at = Some(*day);
                    break;
                }
            }
        };
        match outcome {
            Day::Inspected { revised: written } => {
                inspected += 1;
                revised += i32::from(written);
            }
            Day::WithoutBasis => {
                error!(
                    work_id = work.work_id,
                    %day,
                    "A day of the bank balance the chain completed has no accepted basis, so its revision stops here and the work stays open until the basis is written again"
                );
                stopped_at = Some(*day);
                break;
            }
            Day::Deferred => {
                warn!(
                    work_id = work.work_id,
                    %day,
                    "A line of the ledger was added to an entry dated before this day after it was posted, so the revision of the bank balance waits here until a person looks"
                );
                stopped_at = Some(*day);
                break;
            }
        }
    }
    budget.restored(connection).await?;
    let after_the_range = work.last_day.next_day().unwrap_or(work.last_day);
    let next_day = match (stopped_at, days.last()) {
        (Some(day), _) => day,
        (None, Some(last)) if days.len() == timing.days_at_once as usize => {
            last.next_day().unwrap_or(after_the_range)
        }
        _ => after_the_range,
    };
    sqlx::query(
        "UPDATE bank_balance_revision_work SET next_day = $2, \
           days_inspected = days_inspected + $3, days_revised = days_revised + $4, \
           ended_at = CASE WHEN $2 = last_day + 1 THEN now() END, \
           ended_as = CASE WHEN $2 = last_day + 1 THEN 'COVERED' END \
         WHERE work_id = $1",
    )
    .bind(work.work_id)
    .bind(next_day)
    .bind(inspected)
    .bind(revised)
    .execute(&mut *connection)
    .await?;
    still_the_generation(connection, generation_id).await?;
    Ok(inspected.unsigned_abs())
}

async fn day_revised(
    connection: &mut PgConnection,
    deadline: Deadline,
    generation_id: i64,
    work: &WorkRow,
    day: Date,
) -> Result<Day, Failed> {
    deadline.next_statement(connection).await?;
    let row: DayRow = sqlx::query_as(
        "SELECT original.observation_id, original.observed_watermark::text AS watermark, \
           original.cut_off, \
           coalesce(original.baseline_generation_id = $2 AND original.algorithm_version = $3 \
             AND original.observed_watermark IS NOT NULL, false) AS of_the_chain \
         FROM (SELECT day, observation_id FROM bank_balance_comparison WHERE day = $1 FOR UPDATE) comparison \
         LEFT JOIN bank_balance_observation original ON original.observation_id = comparison.observation_id",
    )
    .bind(day)
    .bind(generation_id)
    .bind(ALGORITHM_VERSION)
    .fetch_one(&mut *connection)
    .await?;
    let (Some(observation_id), Some(watermark), Some(cut_off), true) = (
        row.observation_id,
        row.watermark,
        row.cut_off,
        row.of_the_chain,
    ) else {
        return Ok(Day::Inspected { revised: false });
    };
    deadline.next_statement(connection).await?;
    let deferred: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT {DEFERRED_BEFORE} FROM (SELECT $1::timestamptz AS cut_off) original, \
           (SELECT $2::date AS day) comparison"
    )))
    .bind(cut_off)
    .bind(day)
    .fetch_one(&mut *connection)
    .await?;
    if deferred {
        return Ok(Day::Deferred);
    }
    deadline.next_statement(connection).await?;
    let Some(basis): Option<BasisRow> = sqlx::query_as(ACCEPTED_BASIS)
        .bind(day)
        .fetch_optional(&mut *connection)
        .await?
    else {
        return Ok(Day::WithoutBasis);
    };
    let accepted = Basis {
        total: vector(&basis.total, "the total of the accepted basis")?,
        tail: vector(&basis.tail, "the tail of the accepted basis")?,
    };
    let original = vector(&basis.original_total, "the total of the original basis")?;
    let now = tail_now(connection, deadline, &watermark, cut_off).await?;
    if !now.lines_added_later.is_empty() {
        deadline.next_statement(connection).await?;
        let added = findings_kept(connection, &now.lines_added_later, FoundBy::Revision).await?;
        incident_noted(connection, added).await?;
        return Ok(Day::Deferred);
    }
    let tail_now = vector(&now.tail, "the tail of the revision")?;
    if tail_now == accepted.tail {
        return Ok(Day::Inspected { revised: false });
    }
    let revision = Revised::of(original, accepted, tail_now)
        .ok_or_else(|| Failed(format!("the revision of {day} does not fit in a bigint")))?;
    deadline.next_statement(connection).await?;
    let last_number: Option<i32> = sqlx::query_scalar(
        "SELECT max(number) FROM bank_balance_comparison_revision WHERE day = $1",
    )
    .bind(day)
    .fetch_one(&mut *connection)
    .await?;
    let number = last_number
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| Failed(format!("the revisions of {day} ran out of numbers")))?;
    let basis_number = basis
        .number
        .checked_add(1)
        .ok_or_else(|| Failed(format!("the bases of {day} ran out of numbers")))?;
    deadline.next_statement(connection).await?;
    let revision_id: i64 = sqlx::query_scalar(
        "INSERT INTO bank_balance_comparison_revision (day, number, original_observation_id, work_id, \
           reason, tail, total, changed_from_the_original, changed_from_the_last_accepted, \
           read_xmin, observed_at, original_basis) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::text::xid8, $11, $12) RETURNING revision_id",
    )
    .bind(day)
    .bind(number)
    .bind(observation_id)
    .bind(work.work_id)
    .bind(&work.reason)
    .bind(tail_now.columns().to_vec())
    .bind(revision.total.columns().to_vec())
    .bind(revision.changed_from_the_original.columns().to_vec())
    .bind(revision.changed_from_the_last_accepted.columns().to_vec())
    .bind(&now.read_xmin)
    .bind(now.read_at)
    .bind(&basis.original_basis)
    .fetch_one(&mut *connection)
    .await?;
    deadline.next_statement(connection).await?;
    sqlx::query(
        "INSERT INTO bank_balance_accepted_basis (day, number, original_observation_id, total, tail, \
           cut_off, watermark, generation_id, algorithm_version, source, original_basis, read_xmin, \
           revision_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7::text::xid8, $8, $9, $10, $11, $12::text::xid8, $13)",
    )
    .bind(day)
    .bind(basis_number)
    .bind(observation_id)
    .bind(revision.total.columns().to_vec())
    .bind(tail_now.columns().to_vec())
    .bind(cut_off)
    .bind(&watermark)
    .bind(basis.generation_id)
    .bind(basis.algorithm_version)
    .bind(LATE_ENTRY)
    .bind(&basis.original_basis)
    .bind(&now.read_xmin)
    .bind(revision_id)
    .execute(connection)
    .await?;
    warn!(
        %day,
        number,
        changed_from_the_original = ?revision.changed_from_the_original,
        "Entries that became visible after a completed day of the bank balance change what the ledger held at its cut-off, so the day is revised; its outcome and differences stay as they are"
    );
    Ok(Day::Inspected { revised: true })
}

async fn incident_noted(connection: &mut PgConnection, added: u64) -> Result<(), Failed> {
    let stored = checkpoint_state::read(&mut *connection).await?;
    let moved = checkpoint_state::Moved {
        findings_added: added,
        ..stored.unmoved()
    };
    checkpoint_state::written(connection, &stored, moved, "REVISION").await?;
    Ok(())
}

pub(super) async fn original_accepted(
    connection: &mut PgConnection,
    day: Date,
) -> Result<(), Failed> {
    sqlx::query(
        "INSERT INTO bank_balance_accepted_basis (day, number, original_observation_id, total, tail, \
           cut_off, watermark, generation_id, algorithm_version, source, original_basis, read_xmin) \
         SELECT comparison.day, 1, original.observation_id, \
           CASE WHEN original.mode = 'CHECKPOINT' THEN original.new_total ELSE original.reference END, \
           original.tail, original.cut_off, original.observed_watermark, original.baseline_generation_id, \
           original.algorithm_version, 'ORIGINAL', \
           CASE WHEN original.mode = 'CHECKPOINT' THEN 'PUBLISHED' ELSE 'REFERENCE' END, \
           original.observed_watermark \
         FROM bank_balance_comparison comparison \
         JOIN bank_balance_observation original ON original.observation_id = comparison.observation_id \
         WHERE comparison.day = $1 AND comparison.compared_at IS NOT NULL \
           AND original.baseline_generation_id IS NOT NULL",
    )
    .bind(day)
    .execute(connection)
    .await?;
    Ok(())
}

pub(super) async fn generation_retired(
    connection: &mut PgConnection,
    generation_id: i64,
) -> Result<(), Failed> {
    sqlx::query(
        "UPDATE bank_balance_generation SET retired_at = coalesce(retired_at, now()) \
         WHERE generation_id = $1",
    )
    .bind(generation_id)
    .execute(connection)
    .await?;
    Ok(())
}

pub(super) async fn history_abandoned(
    connection: &mut PgConnection,
    generation_id: i64,
) -> Result<i64, Failed> {
    generation_retired(&mut *connection, generation_id).await?;
    let obligation_id: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "INSERT INTO bank_balance_coverage_obligation (generation_id, algorithm_version, reason, \
           last_check_id, base_observation_id, first_day, last_day, next_day) \
         SELECT $1, $2, $3, last_check.check_id, last_check.next_base_observation_id, \
           days.first_day, days.last_day, days.first_day \
         FROM (SELECT min(day) AS first_day, max(day) AS last_day FROM ({ORIGINALS}) chain) days \
         LEFT JOIN LATERAL (SELECT check_id, next_base_observation_id \
           FROM bank_balance_late_entry_check \
           WHERE generation_id = $1 AND algorithm_version = $2 \
           ORDER BY check_id DESC LIMIT 1) last_check ON true \
         RETURNING obligation_id"
    )))
    .bind(generation_id)
    .bind(ALGORITHM_VERSION)
    .bind(ABANDONED_HISTORY)
    .fetch_one(connection)
    .await?;
    warn!(
        generation_id,
        "The checkpoint of the bank balance starts a new generation, so the old one is retired and its late entries are left to a person"
    );
    Ok(obligation_id)
}

#[derive(Clone, Copy, Debug, Default, FromRow)]
pub struct RevisionCounts {
    pub days_not_revisable: i64,
    pub originals_not_checked: i64,
    pub coverage_abandoned: i64,
    pub work_isolated: i64,
    pub days_owed: i64,
    pub works_open: i64,
    pub work_oldest_seconds: f64,
    pub revisions_of_resolved_days: i64,
}

pub(super) async fn counted(
    pool: &sqlx::PgPool,
    days_counted: i32,
) -> Result<RevisionCounts, Failed> {
    Ok(sqlx::query_as(
        "WITH state AS (SELECT generation_id FROM bank_balance_checkpoint_state), \
         originals AS ( \
           SELECT original.observation_id, original.baseline_generation_id, original.algorithm_version, \
             original.observed_at, \
             original.baseline_generation_id IS NOT NULL AND original.observed_watermark IS NOT NULL AS revisable, \
             EXISTS (SELECT 1 FROM bank_balance_late_entry_check late \
               WHERE late.observation_id = original.observation_id) AS checked \
           FROM bank_balance_comparison comparison \
           JOIN bank_balance_observation original ON original.observation_id = comparison.observation_id \
           WHERE comparison.compared_at IS NOT NULL \
         ), open_work AS ( \
           SELECT work.* FROM bank_balance_revision_work work WHERE work.ended_at IS NULL \
         ) \
         SELECT \
           (SELECT count(*) FROM originals \
             WHERE NOT revisable AND observed_at >= now() - make_interval(days => $2)) AS days_not_revisable, \
           (SELECT count(*) FROM originals WHERE revisable AND NOT checked \
             AND baseline_generation_id IS NOT DISTINCT FROM (SELECT generation_id FROM state) \
             AND algorithm_version = $1) AS originals_not_checked, \
           (SELECT count(*) FROM bank_balance_coverage_obligation \
             WHERE reason = 'ABANDONED_HISTORY' AND ended_at IS NULL) AS coverage_abandoned, \
           (SELECT count(*) FROM open_work \
             WHERE generation_id IS DISTINCT FROM (SELECT generation_id FROM state) OR algorithm_version <> $1) \
           + (SELECT count(*) FROM originals WHERE revisable AND NOT checked \
             AND (baseline_generation_id IS DISTINCT FROM (SELECT generation_id FROM state) \
               OR algorithm_version <> $1)) AS work_isolated, \
           (SELECT count(DISTINCT comparison.day) FROM bank_balance_comparison comparison \
             JOIN open_work ON comparison.day >= open_work.next_day AND comparison.day <= open_work.last_day \
             WHERE comparison.compared_at IS NOT NULL) AS days_owed, \
           (SELECT count(*) FROM open_work) AS works_open, \
           coalesce((SELECT extract(epoch FROM now() - min(detected_at)) FROM open_work), 0)::float8 \
             AS work_oldest_seconds, \
           (SELECT count(*) FROM bank_balance_comparison_revision revision \
             JOIN bank_balance_difference difference ON difference.day = revision.day \
             WHERE difference.resolution = 'RESOLVED_BY_STAFF' \
               AND greatest(revision.observed_at, difference.resolved_at) >= now() - interval '24 hours') \
             AS revisions_of_resolved_days",
    )
    .bind(ALGORITHM_VERSION)
    .bind(days_counted)
    .fetch_one(pool)
    .await?)
}
