use jaypay_common::database::Database;
use sqlx::FromRow;
use time::{Date, OffsetDateTime};

use super::{checkpoint::Failed, checkpoint_state};
use crate::domain::{
    checkpoint::LedgerVector,
    repair::{
        CandidateView, CheckpointView, HeadView, IntegrityEvent, IntegrityFinding, Owed, Owing,
        ReadView, RepairState, RepairView,
    },
};

const HEAD: &str = "\
SELECT checkpoint_id, origin, watermark::text AS watermark, cut_off, summed \
FROM bank_balance_checkpoint WHERE checkpoint_id = $1";

const OPEN_REPAIR: &str = "\
SELECT repair_id, state, quarantined_from_checkpoint_id, scope, scope_reason, \
  earliest_invalid_checkpoint_id, cursor_checkpoint_id, last_failure, started_at, changed_at \
FROM bank_balance_checkpoint_repair WHERE ended_at IS NULL";

const READS: &str = "\
SELECT ordinal, vector, complete, scan_finished, lines_not_of_their_entry, lines_unseen, \
  findings_unsettled, failure, read_at \
FROM bank_balance_checkpoint_repair_read \
WHERE repair_id = $1 AND (complete OR ordinal > \
    (SELECT max(ordinal) FROM bank_balance_checkpoint_repair_read WHERE repair_id = $1) - $2) \
ORDER BY ordinal";

const READS_KEPT: &str =
    "SELECT count(*) FROM bank_balance_checkpoint_repair_read WHERE repair_id = $1";

const LATEST_READS: i64 = 20;

const CANDIDATE: &str = "\
SELECT candidate_id, vector, pending_revision, confirmed_at FROM bank_balance_checkpoint_candidate \
WHERE repair_id = $1";

const FINDINGS: &str = "\
SELECT finding_id, line_id, entry_key, account_type, amount, found_by, found_at, \
  EXISTS (SELECT 1 FROM bank_balance_integrity_event event \
    WHERE event.finding_id = found.finding_id AND event.closes) AS settled \
FROM bank_balance_integrity_finding found \
WHERE $1::bigint IS NULL OR finding_id < $1 \
ORDER BY finding_id DESC LIMIT $2";

const EVENTS: &str = "\
SELECT event.finding_id, batch.event, batch.recorded_at \
FROM bank_balance_integrity_event event \
JOIN bank_balance_integrity_event_batch batch ON batch.batch_id = event.batch_id \
WHERE event.finding_id = ANY($1) ORDER BY batch.recorded_at, batch.batch_id";

macro_rules! owed_sources {
    () => {
        "(SELECT 'COVERAGE' AS owing, obligation_id AS id, reason, generation_id, first_day, next_day, \
  last_day, created_at AS since \
FROM bank_balance_coverage_obligation WHERE ended_at IS NULL \
UNION ALL \
SELECT 'REVISION', work_id, reason, generation_id, first_day, next_day, last_day, detected_at \
FROM bank_balance_revision_work WHERE ended_at IS NULL \
UNION ALL \
SELECT 'RECOUNT', work_id, reason, generation_id, first_day, next_day, last_day, detected_at \
FROM bank_balance_recount_work WHERE ended_at IS NULL) owed"
    };
}

const OWED_PAGE: &str = concat!(
    "SELECT owing, id, reason, generation_id, first_day, next_day, last_day, since FROM ",
    owed_sources!(),
    " WHERE $1::timestamptz IS NULL OR (since, owing, id) > ($1, $2::text, $3) \
     ORDER BY since, owing, id LIMIT $4"
);

const OWED_COUNT: &str = concat!("SELECT count(*) FROM ", owed_sources!());

#[derive(FromRow)]
struct HeadRow {
    checkpoint_id: i64,
    origin: String,
    watermark: String,
    cut_off: OffsetDateTime,
    summed: Vec<Option<i64>>,
}

#[derive(FromRow)]
struct RepairRow {
    repair_id: i64,
    state: String,
    quarantined_from_checkpoint_id: i64,
    scope: Option<String>,
    scope_reason: Option<String>,
    earliest_invalid_checkpoint_id: Option<i64>,
    cursor_checkpoint_id: Option<i64>,
    last_failure: Option<String>,
    started_at: OffsetDateTime,
    changed_at: OffsetDateTime,
}

#[derive(FromRow)]
struct ReadRow {
    ordinal: i32,
    vector: Option<Vec<i64>>,
    complete: bool,
    scan_finished: bool,
    lines_not_of_their_entry: Option<i64>,
    lines_unseen: Option<i64>,
    findings_unsettled: Option<i64>,
    failure: Option<String>,
    read_at: OffsetDateTime,
}

#[derive(FromRow)]
struct CandidateRow {
    candidate_id: i64,
    vector: Vec<i64>,
    pending_revision: i64,
    confirmed_at: OffsetDateTime,
}

#[derive(FromRow)]
struct FindingRow {
    finding_id: i64,
    line_id: i64,
    entry_key: String,
    account_type: String,
    amount: i64,
    found_by: String,
    found_at: OffsetDateTime,
    settled: bool,
}

#[derive(FromRow)]
struct EventRow {
    finding_id: i64,
    event: String,
    recorded_at: OffsetDateTime,
}

#[derive(FromRow)]
struct OwedRow {
    owing: String,
    id: i64,
    reason: String,
    generation_id: i64,
    first_day: Option<Date>,
    next_day: Option<Date>,
    last_day: Option<Date>,
    since: OffsetDateTime,
}

fn vector(columns: &[i64], what: &str) -> Result<LedgerVector, Failed> {
    LedgerVector::from_columns(columns).ok_or_else(|| Failed(format!("the vector of {what}")))
}

pub(super) async fn viewed(
    database: &Database,
    findings_before: Option<i64>,
    findings_at_most: i64,
) -> Result<CheckpointView, Failed> {
    let mut transaction = database.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *transaction)
        .await?;
    let stored = checkpoint_state::read(&mut transaction).await?;
    if !stored.findings_read {
        return Err(Failed("the unsettled integrity findings".to_owned()));
    }
    let head = match stored.head {
        Some(head) => {
            let row: HeadRow = sqlx::query_as(HEAD)
                .bind(head)
                .fetch_one(&mut *transaction)
                .await?;
            Some(HeadView {
                checkpoint_id: row.checkpoint_id,
                origin: row.origin,
                watermark: row.watermark,
                cut_off: row.cut_off,
                summed: row
                    .summed
                    .into_iter()
                    .collect::<Option<Vec<i64>>>()
                    .as_deref()
                    .and_then(LedgerVector::from_columns),
            })
        }
        None => None,
    };
    let repair = match sqlx::query_as::<_, RepairRow>(OPEN_REPAIR)
        .fetch_optional(&mut *transaction)
        .await?
    {
        Some(row) => {
            let reads: Vec<ReadRow> = sqlx::query_as(READS)
                .bind(row.repair_id)
                .bind(LATEST_READS)
                .fetch_all(&mut *transaction)
                .await?;
            let reads_kept: i64 = sqlx::query_scalar(READS_KEPT)
                .bind(row.repair_id)
                .fetch_one(&mut *transaction)
                .await?;
            let candidate: Option<CandidateRow> = sqlx::query_as(CANDIDATE)
                .bind(row.repair_id)
                .fetch_optional(&mut *transaction)
                .await?;
            Some(RepairView {
                repair_id: row.repair_id,
                state: RepairState::named(&row.state)
                    .ok_or_else(|| Failed(format!("repair state {}", row.state)))?,
                quarantined_from: row.quarantined_from_checkpoint_id,
                scope: row.scope,
                scope_reason: row.scope_reason,
                earliest_invalid_checkpoint_id: row.earliest_invalid_checkpoint_id,
                cursor_checkpoint_id: row.cursor_checkpoint_id,
                last_failure: row.last_failure,
                started_at: row.started_at,
                changed_at: row.changed_at,
                reads_kept,
                reads: reads
                    .into_iter()
                    .map(|read| {
                        Ok(ReadView {
                            ordinal: read.ordinal,
                            vector: read
                                .vector
                                .as_deref()
                                .map(|columns| vector(columns, "a read"))
                                .transpose()?,
                            complete: read.complete,
                            scan_finished: read.scan_finished,
                            lines_not_of_their_entry: read.lines_not_of_their_entry,
                            lines_unseen: read.lines_unseen,
                            findings_unsettled: read.findings_unsettled,
                            failure: read.failure,
                            read_at: read.read_at,
                        })
                    })
                    .collect::<Result<_, Failed>>()?,
                candidate: candidate
                    .map(|candidate| {
                        Ok::<_, Failed>(CandidateView {
                            candidate_id: candidate.candidate_id,
                            vector: vector(&candidate.vector, "the candidate")?,
                            pending_revision: candidate.pending_revision,
                            confirmed_at: candidate.confirmed_at,
                        })
                    })
                    .transpose()?,
            })
        }
        None => None,
    };
    let found: Vec<FindingRow> = sqlx::query_as(FINDINGS)
        .bind(findings_before)
        .bind(findings_at_most)
        .fetch_all(&mut *transaction)
        .await?;
    let ids: Vec<i64> = found.iter().map(|finding| finding.finding_id).collect();
    let events: Vec<EventRow> = sqlx::query_as(EVENTS)
        .bind(&ids)
        .fetch_all(&mut *transaction)
        .await?;
    let works_open: i64 = sqlx::query_scalar(OWED_COUNT)
        .fetch_one(&mut *transaction)
        .await?;
    transaction.rollback().await?;
    Ok(CheckpointView {
        revision: stored.revision,
        eligibility: stored.eligibility,
        facts: stored.facts,
        head,
        repair,
        findings: found
            .into_iter()
            .map(|finding| IntegrityFinding {
                events: events
                    .iter()
                    .filter(|event| event.finding_id == finding.finding_id)
                    .map(|event| IntegrityEvent {
                        event: event.event.clone(),
                        recorded_at: event.recorded_at,
                    })
                    .collect(),
                finding_id: finding.finding_id,
                line_id: finding.line_id,
                entry_key: finding.entry_key,
                account_type: finding.account_type,
                amount: finding.amount,
                found_by: finding.found_by,
                found_at: finding.found_at,
                settled: finding.settled,
            })
            .collect(),
        works_open,
    })
}

pub(super) async fn owed(
    database: &Database,
    after: Option<(OffsetDateTime, Owing, i64)>,
    at_most: i64,
) -> Result<(Vec<Owed>, i64), Failed> {
    let mut transaction = database.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *transaction)
        .await?;
    let rows: Vec<OwedRow> = sqlx::query_as(OWED_PAGE)
        .bind(after.map(|(since, _, _)| since))
        .bind(after.map(|(_, owing, _)| owing.name()))
        .bind(after.map(|(_, _, id)| id))
        .bind(at_most)
        .fetch_all(&mut *transaction)
        .await?;
    let total: i64 = sqlx::query_scalar(OWED_COUNT)
        .fetch_one(&mut *transaction)
        .await?;
    transaction.rollback().await?;
    let owed = rows
        .into_iter()
        .map(|row| {
            Ok(Owed {
                id: row.id,
                owing: Owing::named(&row.owing)
                    .ok_or_else(|| Failed(format!("owing {}", row.owing)))?,
                reason: row.reason,
                generation_id: row.generation_id,
                first_day: row.first_day,
                next_day: row.next_day,
                last_day: row.last_day,
                since: row.since,
            })
        })
        .collect::<Result<_, Failed>>()?;
    Ok((owed, total))
}
