use std::time::Duration;

use jaypay_common::database::Database;
use sqlx::{Connection, FromRow, PgConnection, Postgres, Transaction, postgres::PgConnectOptions};
use time::OffsetDateTime;
use tracing::{error, info, warn};

use super::{
    checkpoint::{Failed, INCREMENT_COUNTED_NOW, generation_seen_now},
    checkpoint_state::{self, Stored},
    sum_verification::{
        Fence, LEDGER_CLOSED_AT_A_CHECKPOINT, lock_of_the_comparison, waited_too_long,
    },
};
use crate::domain::{
    checkpoint::{ALGORITHM_VERSION, Boundary, GenerationSeen, Held, LedgerVector, PostingXid},
    repair::{Broken, Increment, Link, Recounted, RepairRun, Scope, Walked},
};

const LINKS_A_RUN: i64 = 200;
const READS_A_RUN: usize = 4;
const NUMERIC_VALUE_OUT_OF_RANGE: &str = "22003";

const ALONE: &str = "SELECT pg_try_advisory_lock(hashtext('bank_balance_checkpoint_repair'))";
const LET_GO: &str = "SELECT pg_advisory_unlock(hashtext('bank_balance_checkpoint_repair'))";

const OPEN: &str = "\
SELECT repair.repair_id, repair.head_checkpoint_id, repair.generation_id, \
  repair.quarantined_from_checkpoint_id, repair.watermark::text AS watermark, repair.cut_off, \
  repair.cursor_checkpoint_id, repair.validated, \
  repair.validated_watermark::text AS validated_watermark, repair.validated_cut_off, \
  repair.scope, repair.state, \
  repair.bound_at_revision, \
  head.watermark = repair.watermark AND head.cut_off = repair.cut_off AS boundary_holds \
FROM bank_balance_checkpoint_repair repair \
JOIN bank_balance_checkpoint head ON head.checkpoint_id = repair.head_checkpoint_id \
WHERE repair.ended_at IS NULL FOR UPDATE OF repair FOR SHARE OF head";

const STARTED: &str = "\
INSERT INTO bank_balance_checkpoint_repair (generation_id, algorithm_version, head_checkpoint_id, \
  watermark, cut_off, quarantined_from_checkpoint_id, bound_at_revision, scope, scope_reason, state) \
SELECT $4, $5, head.checkpoint_id, head.watermark, head.cut_off, \
  $2, $3, CASE WHEN disposed THEN 'ROOT' END, CASE WHEN disposed THEN $6 END, \
  CASE WHEN disposed THEN 'READING' ELSE 'LOCATING' END \
FROM bank_balance_checkpoint head, LATERAL (SELECT EXISTS (SELECT 1 \
  FROM bank_balance_checkpoint_repair earlier \
  WHERE earlier.head_checkpoint_id = head.checkpoint_id \
    AND earlier.quarantined_from_checkpoint_id = $2 \
    AND earlier.disposed_by_request_id IS NOT NULL) AS disposed) after_a_disposition \
WHERE head.checkpoint_id = $1 \
RETURNING repair_id, head_checkpoint_id, generation_id, quarantined_from_checkpoint_id, \
  watermark::text AS watermark, cut_off, cursor_checkpoint_id, validated, \
  validated_watermark::text AS validated_watermark, validated_cut_off, scope, state, \
  bound_at_revision, true AS boundary_holds";

const SUPERSEDED: &str = "\
UPDATE bank_balance_checkpoint_repair SET state = 'SUPERSEDED', superseded_why = $2, \
  changed_at = now(), progressed_at = now(), ended_at = now() \
WHERE repair_id = $1";

const LINKS: &str = "\
SELECT checkpoint_id, built_on_checkpoint_id, root_checkpoint_id, generation_id, algorithm_version, \
  watermark::text AS watermark, cut_off, summed, closed_since, dated_since \
FROM bank_balance_checkpoint \
WHERE coalesce(root_checkpoint_id, checkpoint_id) = \
    (SELECT coalesce(root_checkpoint_id, checkpoint_id) FROM bank_balance_checkpoint \
      WHERE checkpoint_id = $1) \
  AND checkpoint_id <= $1 AND checkpoint_id >= coalesce($2, 0) \
ORDER BY checkpoint_id LIMIT $3";

const LEADS_TO_ITS_ROOT: &str = "\
WITH RECURSIVE head AS (SELECT checkpoint_id, coalesce(root_checkpoint_id, checkpoint_id) AS root \
    FROM bank_balance_checkpoint WHERE checkpoint_id = $1), \
  steps (checkpoint_id, built_on_checkpoint_id, root_checkpoint_id, generation_id, \
    algorithm_version, depth) AS ( \
    SELECT checkpoint_id, built_on_checkpoint_id, root_checkpoint_id, generation_id, \
      algorithm_version, 1 \
    FROM bank_balance_checkpoint WHERE checkpoint_id = $1 \
    UNION ALL \
    SELECT parent.checkpoint_id, parent.built_on_checkpoint_id, parent.root_checkpoint_id, \
      parent.generation_id, parent.algorithm_version, steps.depth + 1 \
    FROM bank_balance_checkpoint parent JOIN steps ON parent.checkpoint_id = steps.built_on_checkpoint_id \
    WHERE steps.depth <= (SELECT count(*) FROM bank_balance_checkpoint)) \
SELECT coalesce(bool_and(coalesce(steps.root_checkpoint_id, steps.checkpoint_id) = head.root \
      AND steps.generation_id = $2 AND steps.algorithm_version = $3) \
    AND bool_or(steps.built_on_checkpoint_id IS NULL AND steps.checkpoint_id = head.root) \
    AND count(*) = (SELECT count(*) FROM bank_balance_checkpoint chained \
      WHERE coalesce(chained.root_checkpoint_id, chained.checkpoint_id) = head.root \
        AND chained.checkpoint_id <= $1), false) \
FROM steps, head GROUP BY head.root";

const LINKS_AS_THEY_ARE: &str = "\
SELECT checkpoint_id, built_on_checkpoint_id, root_checkpoint_id, generation_id, algorithm_version, \
  watermark::text AS watermark, cut_off, summed, closed_since, dated_since \
FROM bank_balance_checkpoint WHERE checkpoint_id = ANY($1) ORDER BY checkpoint_id FOR SHARE";

const WALKED: &str = "\
UPDATE bank_balance_checkpoint_repair SET cursor_checkpoint_id = $2, validated = $3, \
  validated_watermark = $4::text::xid8, validated_cut_off = $5, last_failure = NULL, changed_at = now(), progressed_at = now() \
WHERE repair_id = $1";

const LOCATED: &str = "\
UPDATE bank_balance_checkpoint_repair SET earliest_invalid_checkpoint_id = $2, scope = $3, \
  scope_reason = $4, last_failure = NULL, changed_at = now(), progressed_at = now() \
WHERE repair_id = $1";

const FAILED: &str = "\
UPDATE bank_balance_checkpoint_repair SET last_failure = $2, changed_at = now() WHERE repair_id = $1";

const READ: &str = "\
SELECT ARRAY[reference.openings, reference.remittances, reference.payouts, reference.other, \
    reference.recharges_held, reference.entries, reference.lines]::bigint[] AS vector, \
  pg_snapshot_xmin(pg_current_snapshot())::text AS snapshot_xmin \
FROM (";

const SCAN: &str = "\
SELECT (SELECT count(*) FROM ledger_line line \
    JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
    WHERE line.posting_xid IS DISTINCT FROM entry.posting_xid) AS lines_not_of_their_entry, \
  (SELECT count(*) FROM ledger_line line \
    JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
    WHERE line.posting_xid IS DISTINCT FROM entry.posting_xid \
      AND NOT EXISTS (SELECT 1 FROM bank_balance_integrity_finding found \
        WHERE found.line_id = line.line_id)) AS lines_unseen, \
  (SELECT count(*) FROM bank_balance_integrity_finding found \
    WHERE NOT EXISTS (SELECT 1 FROM bank_balance_integrity_event event \
      WHERE event.finding_id = found.finding_id AND event.closes)) AS findings_unsettled";

const QUARANTINED_AND_GOING: &str = "\
SELECT quarantined_from_checkpoint_id IS NOT NULL AND history_stopped IS NULL \
FROM bank_balance_checkpoint_state";

pub(super) const INCARNATION_HELD: &str = "SELECT the_only_row FROM payout_control FOR SHARE";

const READ_KEPT: &str = "\
INSERT INTO bank_balance_checkpoint_repair_read (repair_id, ordinal, watermark, cut_off, vector, \
  snapshot_xmin, lines_not_of_their_entry, lines_unseen, findings_unsettled, scan_finished, \
  complete, failure, read_at) \
SELECT $1, coalesce(max(ordinal), 0) + 1, $2::text::xid8, $3, $4, $5::text::xid8, $6, $7, $8, $9, \
  $10, $11, $12 \
FROM bank_balance_checkpoint_repair_read WHERE repair_id = $1 \
RETURNING read_id";

const EARLIER_COMPLETE: &str = "\
SELECT read_id, vector FROM bank_balance_checkpoint_repair_read \
WHERE repair_id = $1 AND complete AND read_id < $2 ORDER BY read_id DESC LIMIT 1";

const MOVED_TO: &str = "\
UPDATE bank_balance_checkpoint_repair SET state = $2, last_failure = NULL, changed_at = now(), \
  progressed_at = now() \
WHERE repair_id = $1";

const REBOUND: &str =
    "UPDATE bank_balance_checkpoint_repair SET bound_at_revision = $2 WHERE repair_id = $1";

const READ_AGAIN: &str = "\
UPDATE bank_balance_checkpoint_repair SET state = 'READING', last_failure = $2, changed_at = now(), \
  progressed_at = CASE WHEN $3 THEN now() ELSE progressed_at END \
WHERE repair_id = $1";

const CANDIDATE: &str = "\
INSERT INTO bank_balance_checkpoint_candidate (repair_id, first_read_id, second_read_id, vector, \
  pending_revision) \
VALUES ($1, $2, $3, $4, $5)";

#[derive(Clone, Debug, FromRow)]
struct Run {
    repair_id: i64,
    head_checkpoint_id: i64,
    generation_id: i64,
    quarantined_from_checkpoint_id: i64,
    watermark: String,
    cut_off: OffsetDateTime,
    cursor_checkpoint_id: Option<i64>,
    validated: Option<Vec<i64>>,
    validated_watermark: Option<String>,
    validated_cut_off: Option<OffsetDateTime>,
    scope: Option<String>,
    state: String,
    bound_at_revision: i64,
    boundary_holds: bool,
}

impl Run {
    fn bound_to(&self, stored: &Stored) -> bool {
        self.boundary_holds
            && stored.revision == self.bound_at_revision
            && stored.head == Some(self.head_checkpoint_id)
            && stored.generation_id == Some(self.generation_id)
            && stored.facts.quarantined_from == Some(self.quarantined_from_checkpoint_id)
    }
}

#[derive(FromRow)]
struct LinkRow {
    checkpoint_id: i64,
    built_on_checkpoint_id: Option<i64>,
    root_checkpoint_id: Option<i64>,
    generation_id: i64,
    algorithm_version: i32,
    watermark: String,
    cut_off: OffsetDateTime,
    summed: Vec<Option<i64>>,
    closed_since: Option<Vec<Option<i64>>>,
    dated_since: Option<Vec<Option<i64>>>,
}

impl LinkRow {
    fn link(&self) -> Result<Link, Failed> {
        let id = self.checkpoint_id;
        let increment = match (&self.closed_since, &self.dated_since) {
            (Some(closed), Some(dated)) => Some(Increment {
                closed_since: whole(closed, id)?,
                dated_since: whole(dated, id)?,
            }),
            _ => None,
        };
        Ok(Link {
            checkpoint_id: id,
            built_on: self.built_on_checkpoint_id,
            root: self.root_checkpoint_id,
            generation_id: self.generation_id,
            algorithm_version: self.algorithm_version,
            boundary: Boundary {
                watermark: PostingXid::named(&self.watermark)
                    .ok_or_else(|| Failed(format!("watermark of checkpoint {id}")))?,
                cut_off: self.cut_off,
            },
            summed: whole(&self.summed, id)?,
            increment,
        })
    }
}

#[derive(FromRow)]
struct CountedRow {
    closed_since: Vec<i64>,
    dated_since: Vec<i64>,
}

#[derive(FromRow)]
struct ReadRow {
    vector: Vec<i64>,
    snapshot_xmin: String,
}

#[derive(FromRow)]
struct ScanRow {
    lines_not_of_their_entry: i64,
    lines_unseen: i64,
    findings_unsettled: i64,
}

#[derive(FromRow)]
struct EarlierRow {
    read_id: i64,
    vector: Vec<i64>,
}

struct CandidateRead {
    vector: Option<Vec<i64>>,
    snapshot_xmin: Option<String>,
    scan: Option<ScanRow>,
    failure: Option<String>,
    read_at: OffsetDateTime,
}

impl CandidateRead {
    fn complete(&self, watermark: PostingXid) -> bool {
        let reached = self
            .snapshot_xmin
            .as_deref()
            .and_then(PostingXid::named)
            .is_some_and(|xmin| xmin >= watermark);
        self.failure.is_none()
            && reached
            && self
                .scan
                .as_ref()
                .is_some_and(|scan| scan.lines_unseen == 0 && scan.findings_unsettled == 0)
    }
}

fn vector(columns: &[i64], checkpoint_id: i64) -> Result<LedgerVector, Failed> {
    LedgerVector::from_columns(columns)
        .ok_or_else(|| Failed(format!("sums of checkpoint {checkpoint_id}")))
}

fn whole(columns: &[Option<i64>], checkpoint_id: i64) -> Result<LedgerVector, Failed> {
    let columns: Option<Vec<i64>> = columns.iter().copied().collect();
    vector(
        &columns.ok_or_else(|| Failed(format!("a null sum of checkpoint {checkpoint_id}")))?,
        checkpoint_id,
    )
}

fn failure_kind(failure: &sqlx::Error) -> &'static str {
    let code = failure
        .as_database_error()
        .and_then(|database| database.code());
    match code.as_deref() {
        Some("57014") => "TIMED_OUT",
        Some("55P03") => "LOCK_NOT_AVAILABLE",
        Some("40001") | Some("40P01") => "SERIALIZATION_FAILED",
        _ if unreadable(failure) => "UNREADABLE",
        _ => "DATABASE_FAILED",
    }
}

async fn connected(options: &PgConnectOptions, wait: Duration) -> Result<PgConnection, Failed> {
    tokio::time::timeout(wait, PgConnection::connect_with(options))
        .await
        .map_err(|_| {
            Failed(format!(
                "the repair had no connection of its own within {} ms",
                wait.as_millis()
            ))
        })?
        .map_err(Failed::from)
}

#[derive(Clone, Copy)]
pub(super) struct RepairTiming {
    pub(super) statements_take_at_most: Duration,
    pub(super) waits_for_a_comparison_for_at_most: Duration,
}

pub(super) async fn repair(database: &Database, timing: RepairTiming) -> Result<RepairRun, Failed> {
    let mut alone = connected(
        &database.pool().connect_options(),
        timing.statements_take_at_most,
    )
    .await?;
    sqlx::query("SELECT set_config('statement_timeout', $1, false)")
        .bind(timing.statements_take_at_most.as_millis().to_string())
        .execute(&mut alone)
        .await?;
    if !sqlx::query_scalar::<_, bool>(ALONE)
        .fetch_one(&mut alone)
        .await?
    {
        return Ok(RepairRun::AnotherInstance);
    }
    let run = repaired(&mut alone, timing).await;
    if let Err(failure) = sqlx::query(LET_GO).execute(&mut alone).await {
        warn!(
            error = %failure,
            "Could not give back the lock of the repair of the checkpoint of the bank balance, so it is given back when its connection closes"
        );
    }
    run
}

async fn fenced(
    alone: &mut PgConnection,
    timing: RepairTiming,
) -> Result<Option<Transaction<'_, Postgres>>, Failed> {
    let mut transaction = alone.begin().await?;
    match lock_of_the_comparison(
        &mut transaction,
        timing.waits_for_a_comparison_for_at_most,
        timing.statements_take_at_most,
    )
    .await
    {
        Ok(Fence::Ours) => Ok(Some(transaction)),
        Ok(Fence::Superseded) => {
            transaction.rollback().await?;
            Ok(None)
        }
        Err(not_locked) if waited_too_long(&not_locked) => {
            warn!(
                "The repair of the checkpoint of the bank balance waited too long for the lock of the comparison, so it writes nothing and goes on at the next look"
            );
            transaction.rollback().await?;
            Ok(None)
        }
        Err(not_locked) => Err(not_locked.into()),
    }
}

enum Bound {
    Run(Stored),
    Fenced,
    Superseded,
}

async fn bound<'c>(
    alone: &'c mut PgConnection,
    timing: RepairTiming,
    ours: &Run,
) -> Result<(Bound, Option<Transaction<'c, Postgres>>), Failed> {
    let Some(mut transaction) = fenced(alone, timing).await? else {
        return Ok((Bound::Fenced, None));
    };
    let stored = checkpoint_state::read(&mut transaction).await?;
    let open: Option<Run> = sqlx::query_as(OPEN)
        .fetch_optional(&mut *transaction)
        .await?;
    match open {
        Some(run)
            if run.repair_id == ours.repair_id
                && run.cursor_checkpoint_id == ours.cursor_checkpoint_id
                && run.scope == ours.scope
                && run.state == ours.state
                && run.bound_to(&stored)
                && stored.facts.repairs() =>
        {
            Ok((Bound::Run(stored), Some(transaction)))
        }
        _ => {
            transaction.commit().await?;
            Ok((Bound::Superseded, None))
        }
    }
}

async fn started(
    alone: &mut PgConnection,
    timing: RepairTiming,
) -> Result<Result<Run, RepairRun>, Failed> {
    let quarantined: bool = sqlx::query_scalar(QUARANTINED_AND_GOING)
        .fetch_one(&mut *alone)
        .await?;
    if !quarantined {
        return Ok(Err(RepairRun::NothingToRepair));
    }
    let Some(mut transaction) = fenced(alone, timing).await? else {
        return Ok(Err(RepairRun::Fenced));
    };
    let stored = checkpoint_state::read(&mut transaction).await?;
    if stored.facts.quarantined_from.is_some()
        && stored.facts.stopped.is_none()
        && let Some(held) = held_by(generation_seen_now(&mut transaction).await?)
    {
        return Ok(Err(stopped_by(transaction, &stored, held).await?));
    }
    let open: Option<Run> = sqlx::query_as(OPEN)
        .fetch_optional(&mut *transaction)
        .await?;
    let (Some(head), Some(generation_id), Some(quarantined_from), true) = (
        stored.head,
        stored.generation_id,
        stored.facts.quarantined_from,
        stored.facts.repairs(),
    ) else {
        transaction.commit().await?;
        return Ok(Err(RepairRun::NothingToRepair));
    };
    if let Some(run) = open {
        if run.bound_to(&stored) {
            transaction.commit().await?;
            return Ok(Ok(run));
        }
        sqlx::query(SUPERSEDED)
            .bind(run.repair_id)
            .bind("STATE_MOVED")
            .execute(&mut *transaction)
            .await?;
    }
    let stored =
        checkpoint_state::written_by_the_repair(&mut transaction, &stored, stored.unmoved())
            .await?;
    let run: Run = sqlx::query_as(STARTED)
        .bind(head)
        .bind(quarantined_from)
        .bind(stored.revision)
        .bind(generation_id)
        .bind(ALGORITHM_VERSION)
        .bind(Broken::Disposed.name())
        .fetch_one(&mut *transaction)
        .await?;
    transaction.commit().await?;
    info!(
        repair_id = run.repair_id,
        head,
        quarantined_from,
        "The checkpoint of the bank balance is quarantined, so a repair locates its earliest wrong step and reads the candidate twice"
    );
    Ok(Ok(run))
}

pub(super) async fn generation_held_now(
    connection: &mut PgConnection,
) -> Result<GenerationSeen, Failed> {
    sqlx::query(INCARNATION_HELD)
        .execute(&mut *connection)
        .await?;
    generation_seen_now(connection).await
}

fn held_by(seen: GenerationSeen) -> Option<Held> {
    match seen {
        GenerationSeen::Same => None,
        GenerationSeen::Changed => Some(Held::GenerationChanged),
        GenerationSeen::Unreadable => Some(Held::GenerationUnreadable),
    }
}

async fn stopped_by(
    mut transaction: Transaction<'_, Postgres>,
    stored: &Stored,
    held: Held,
) -> Result<RepairRun, Failed> {
    let mut moved = stored.unmoved();
    moved.facts = moved.facts.after_held(held);
    checkpoint_state::written(&mut transaction, stored, moved, "REPAIR").await?;
    transaction.commit().await?;
    error!(
        seen = held.name(),
        "The repair of the checkpoint of the bank balance saw the writer of the ledger change or become unreadable, so the history of the checkpoint stops and the repair ends"
    );
    Ok(RepairRun::Stopped)
}

async fn writer_stopped(
    alone: &mut PgConnection,
    timing: RepairTiming,
    run: &Run,
) -> Result<Option<RepairRun>, Failed> {
    let mut reading = alone.begin().await?;
    let seen = generation_seen_now(&mut reading).await?;
    reading.rollback().await?;
    if held_by(seen).is_none() {
        return Ok(None);
    }
    let Some(mut transaction) = fenced(alone, timing).await? else {
        return Ok(Some(RepairRun::Fenced));
    };
    let stored = checkpoint_state::read(&mut transaction).await?;
    let seen_under_the_lock = generation_held_now(&mut transaction).await?;
    let Some(held) = held_by(seen_under_the_lock).filter(|_| run.bound_to(&stored)) else {
        transaction.rollback().await?;
        return Ok(None);
    };
    Ok(Some(stopped_by(transaction, &stored, held).await?))
}

async fn repaired(alone: &mut PgConnection, timing: RepairTiming) -> Result<RepairRun, Failed> {
    let run = match started(alone, timing).await? {
        Ok(run) => run,
        Err(nothing) => return Ok(nothing),
    };
    if let Some(stopped) = writer_stopped(alone, timing, &run).await? {
        return Ok(stopped);
    }
    if run.state == "CONFIRMED" {
        return Ok(RepairRun::Confirmed);
    }
    let mut run = if run.scope.is_none() {
        match walked(alone, timing, run).await? {
            Ok(run) => run,
            Err(reached) => return Ok(reached),
        }
    } else {
        run
    };
    for _ in 0..READS_A_RUN {
        if let Some(stopped) = writer_stopped(alone, timing, &run).await? {
            return Ok(stopped);
        }
        match read_once(alone, timing, &run).await? {
            RepairRun::Reading => "READING".clone_into(&mut run.state),
            reached => return Ok(reached),
        }
    }
    Ok(RepairRun::Reading)
}

fn overflowed(failure: &sqlx::Error) -> bool {
    matches!(failure, sqlx::Error::Database(failure) if failure.code().as_deref() == Some(NUMERIC_VALUE_OUT_OF_RANGE))
}

fn unreadable(failure: &sqlx::Error) -> bool {
    match failure {
        sqlx::Error::ColumnDecode { .. } | sqlx::Error::Decode(_) => true,
        sqlx::Error::Database(failure) => failure.code().is_some_and(|code| code.starts_with("22")),
        _ => false,
    }
}

async fn recounted(
    connection: &mut PgConnection,
    link: &Link,
    parent: Option<&Link>,
) -> Result<Recounted, sqlx::Error> {
    match parent {
        None => {
            let row: ReadRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "{READ}{LEDGER_CLOSED_AT_A_CHECKPOINT}) reference"
            )))
            .bind(link.boundary.cut_off)
            .bind(link.boundary.watermark.text())
            .fetch_one(connection)
            .await?;
            Ok(Recounted::Root(
                LedgerVector::from_columns(&row.vector).unwrap_or_default(),
            ))
        }
        Some(parent) => {
            let row: CountedRow =
                sqlx::query_as(sqlx::AssertSqlSafe(INCREMENT_COUNTED_NOW.as_str()))
                    .bind(parent.boundary.watermark.text())
                    .bind(parent.boundary.cut_off)
                    .bind(link.boundary.watermark.text())
                    .bind(link.boundary.cut_off)
                    .fetch_one(connection)
                    .await?;
            Ok(Recounted::Increment(Increment {
                closed_since: LedgerVector::from_columns(&row.closed_since).unwrap_or_default(),
                dated_since: LedgerVector::from_columns(&row.dated_since).unwrap_or_default(),
            }))
        }
    }
}

async fn located(
    alone: &mut PgConnection,
    timing: RepairTiming,
    run: &Run,
    scope: Scope,
) -> Result<RepairRun, Failed> {
    let (bound, transaction) = bound(alone, timing, run).await?;
    let (stored, mut transaction) = match (bound, transaction) {
        (Bound::Run(stored), Some(transaction)) => (stored, transaction),
        (Bound::Fenced, _) => return Ok(RepairRun::Fenced),
        _ => return Ok(RepairRun::Superseded),
    };
    if let Some(held) = held_by(generation_held_now(&mut transaction).await?) {
        return stopped_by(transaction, &stored, held).await;
    }
    scope_kept(&mut transaction, run, scope).await?;
    transaction.commit().await?;
    Ok(scope_located(run, scope))
}

async fn scope_kept(connection: &mut PgConnection, run: &Run, scope: Scope) -> Result<(), Failed> {
    let (earliest, reason) = scope.located();
    sqlx::query(LOCATED)
        .bind(run.repair_id)
        .bind(earliest)
        .bind(scope.name())
        .bind(reason)
        .execute(connection)
        .await?;
    Ok(())
}

fn scope_located(run: &Run, scope: Scope) -> RepairRun {
    let (earliest, reason) = scope.located();
    warn!(
        repair_id = run.repair_id,
        scope = scope.name(),
        earliest_invalid_checkpoint_id = earliest,
        reason,
        "The repair of the checkpoint of the bank balance located how far back the chain is wrong"
    );
    RepairRun::Located(scope)
}

async fn still_as_walked(
    transaction: &mut Transaction<'_, Postgres>,
    walked_on: &[Link],
) -> Result<bool, Failed> {
    let ids: Vec<i64> = walked_on.iter().map(|link| link.checkpoint_id).collect();
    let rows: Vec<LinkRow> = sqlx::query_as(LINKS_AS_THEY_ARE)
        .bind(&ids)
        .fetch_all(&mut **transaction)
        .await?;
    let now: Vec<Option<Link>> = rows.iter().map(|row| row.link().ok()).collect();
    let mut walked: Vec<Option<Link>> = walked_on.iter().copied().map(Some).collect();
    walked.sort_by_key(|link| link.map(|link| link.checkpoint_id));
    Ok(now == walked)
}

async fn chain_read(
    alone: &mut PgConnection,
    run: &Run,
) -> Result<(Vec<LinkRow>, bool), sqlx::Error> {
    let rows: Vec<LinkRow> = sqlx::query_as(LINKS)
        .bind(run.head_checkpoint_id)
        .bind(run.cursor_checkpoint_id)
        .bind(LINKS_A_RUN + i64::from(run.cursor_checkpoint_id.is_some()))
        .fetch_all(&mut *alone)
        .await?;
    let leads_to_its_root = sqlx::query_scalar::<_, bool>(LEADS_TO_ITS_ROOT)
        .bind(run.head_checkpoint_id)
        .bind(run.generation_id)
        .bind(ALGORITHM_VERSION)
        .fetch_optional(&mut *alone)
        .await?
        .unwrap_or(false);
    Ok((rows, leads_to_its_root))
}

async fn walked(
    alone: &mut PgConnection,
    timing: RepairTiming,
    mut run: Run,
) -> Result<Result<Run, RepairRun>, Failed> {
    let chain = chain_read(alone, &run).await;
    let (rows, leads_to_its_root) = match chain {
        Ok(chain) => chain,
        Err(failure) => {
            note_failure(alone, timing, &run, &failure).await?;
            return Ok(Err(RepairRun::Locating));
        }
    };
    if !leads_to_its_root
        || rows
            .iter()
            .any(|row| row.generation_id != run.generation_id)
    {
        return Ok(Err(located(
            alone,
            timing,
            &run,
            Scope::Root(Broken::Lineage),
        )
        .await?));
    }
    let mut links = rows.iter().map(LinkRow::link);
    let mut parent: Option<(Link, LedgerVector)> = match (run.cursor_checkpoint_id, &run.validated)
    {
        (Some(cursor), Some(validated)) => match links.next() {
            Some(Ok(link))
                if link.checkpoint_id == cursor
                    && link.summed == vector(validated, cursor)?
                    && run.validated_watermark.as_deref()
                        == Some(link.boundary.watermark.text().as_str())
                    && run.validated_cut_off == Some(link.boundary.cut_off) =>
            {
                let prefix = link.summed;
                Some((link, prefix))
            }
            _ => {
                return Ok(Err(located(
                    alone,
                    timing,
                    &run,
                    Scope::Root(Broken::Lineage),
                )
                .await?));
            }
        },
        _ => None,
    };
    for link in links {
        let Ok(link) = link else {
            return Ok(Err(located(
                alone,
                timing,
                &run,
                Scope::Root(Broken::Unreadable),
            )
            .await?));
        };
        let mut reading = alone.begin().await?;
        sqlx::query("SELECT set_config('statement_timeout', $1, true)")
            .bind(timing.statements_take_at_most.as_millis().to_string())
            .execute(&mut *reading)
            .await?;
        let counted = recounted(&mut reading, &link, parent.as_ref().map(|(link, _)| link)).await;
        reading.rollback().await?;
        let counted = match counted {
            Ok(counted) => counted,
            Err(failure) if overflowed(&failure) => {
                return Ok(Err(located(
                    alone,
                    timing,
                    &run,
                    Scope::Root(Broken::Overflow),
                )
                .await?));
            }
            Err(failure) if unreadable(&failure) => {
                return Ok(Err(located(
                    alone,
                    timing,
                    &run,
                    Scope::Root(Broken::Unreadable),
                )
                .await?));
            }
            Err(failure) => {
                note_failure(alone, timing, &run, &failure).await?;
                return Ok(Err(RepairRun::Locating));
            }
        };
        match link.walked(
            parent.as_ref().map(|(link, prefix)| (link, *prefix)),
            counted,
        ) {
            Walked::Valid(prefix) => {
                let (bound, transaction) = bound(alone, timing, &run).await?;
                let (stored, mut transaction) = match (bound, transaction) {
                    (Bound::Run(stored), Some(transaction)) => (stored, transaction),
                    (Bound::Fenced, _) => return Ok(Err(RepairRun::Fenced)),
                    _ => return Ok(Err(RepairRun::Superseded)),
                };
                if let Some(held) = held_by(generation_held_now(&mut transaction).await?) {
                    return Ok(Err(stopped_by(transaction, &stored, held).await?));
                }
                let walked_on: Vec<Link> = parent
                    .iter()
                    .map(|(parent, _)| *parent)
                    .chain([link])
                    .collect();
                if !still_as_walked(&mut transaction, &walked_on).await? {
                    transaction.rollback().await?;
                    return Ok(Err(located(
                        alone,
                        timing,
                        &run,
                        Scope::Root(Broken::Lineage),
                    )
                    .await?));
                }
                sqlx::query(WALKED)
                    .bind(run.repair_id)
                    .bind(link.checkpoint_id)
                    .bind(prefix.columns().to_vec())
                    .bind(link.boundary.watermark.text())
                    .bind(link.boundary.cut_off)
                    .execute(&mut *transaction)
                    .await?;
                if link.checkpoint_id == run.head_checkpoint_id {
                    let scope = Scope::Root(Broken::NothingFound);
                    scope_kept(&mut transaction, &run, scope).await?;
                    transaction.commit().await?;
                    return Ok(Err(scope_located(&run, scope)));
                }
                transaction.commit().await?;
                run.cursor_checkpoint_id = Some(link.checkpoint_id);
                parent = Some((link, prefix));
            }
            Walked::Invalid => {
                return Ok(Err(located(
                    alone,
                    timing,
                    &run,
                    Scope::FromStep(link.checkpoint_id),
                )
                .await?));
            }
            Walked::Broken(broken) => {
                return Ok(Err(located(alone, timing, &run, Scope::Root(broken)).await?));
            }
        }
    }
    match parent {
        Some((last, _)) if last.checkpoint_id == run.head_checkpoint_id => Ok(Err(located(
            alone,
            timing,
            &run,
            Scope::Root(Broken::NothingFound),
        )
        .await?)),
        Some(_) => Ok(Err(RepairRun::Locating)),
        None => Ok(Err(located(
            alone,
            timing,
            &run,
            Scope::Root(Broken::Lineage),
        )
        .await?)),
    }
}

async fn note_failure(
    alone: &mut PgConnection,
    timing: RepairTiming,
    run: &Run,
    failure: &sqlx::Error,
) -> Result<(), Failed> {
    let (bound, transaction) = bound(alone, timing, run).await?;
    if let (Bound::Run(..), Some(mut transaction)) = (bound, transaction) {
        sqlx::query(FAILED)
            .bind(run.repair_id)
            .bind(failure_kind(failure))
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
    }
    warn!(
        repair_id = run.repair_id,
        error = %failure,
        "The repair of the checkpoint of the bank balance did not finish a read in time, and goes on at the next look"
    );
    Ok(())
}

async fn candidate_read(
    alone: &mut PgConnection,
    timing: RepairTiming,
    run: &Run,
) -> Result<CandidateRead, Failed> {
    let mut transaction = alone.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *transaction)
        .await?;
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(timing.statements_take_at_most.as_millis().to_string())
        .execute(&mut *transaction)
        .await?;
    let read_at = OffsetDateTime::now_utc();
    let read: Result<ReadRow, sqlx::Error> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{READ}{LEDGER_CLOSED_AT_A_CHECKPOINT}) reference"
    )))
    .bind(run.cut_off)
    .bind(&run.watermark)
    .fetch_one(&mut *transaction)
    .await;
    let read = match read {
        Ok(read) => read,
        Err(failure) => {
            transaction.rollback().await?;
            warn!(
                error = %failure,
                "The ledger was not read for the candidate of the checkpoint, so the read is not complete"
            );
            return Ok(CandidateRead {
                vector: None,
                snapshot_xmin: None,
                scan: None,
                failure: Some(failure_kind(&failure).to_owned()),
                read_at,
            });
        }
    };
    let scan: Result<ScanRow, sqlx::Error> =
        sqlx::query_as(SCAN).fetch_one(&mut *transaction).await;
    transaction.rollback().await?;
    let (scan, failure) = match scan {
        Ok(scan) => (Some(scan), None),
        Err(failure) => {
            warn!(
                error = %failure,
                "The lines of the ledger were not scanned while the candidate of the checkpoint was read, so the read is not complete"
            );
            (None, Some(failure_kind(&failure).to_owned()))
        }
    };
    Ok(CandidateRead {
        vector: Some(read.vector),
        snapshot_xmin: Some(read.snapshot_xmin),
        scan,
        failure,
        read_at,
    })
}

async fn read_once(
    alone: &mut PgConnection,
    timing: RepairTiming,
    run: &Run,
) -> Result<RepairRun, Failed> {
    let watermark = PostingXid::named(&run.watermark)
        .ok_or_else(|| Failed(format!("watermark of repair {}", run.repair_id)))?;
    let read = candidate_read(alone, timing, run).await?;
    let complete = read.complete(watermark);
    let (bound, transaction) = bound(alone, timing, run).await?;
    let (stored, mut transaction) = match (bound, transaction) {
        (Bound::Run(stored), Some(transaction)) => (stored, transaction),
        (Bound::Fenced, _) => return Ok(RepairRun::Fenced),
        _ => return Ok(RepairRun::Superseded),
    };
    if let Some(held) = held_by(generation_seen_now(&mut transaction).await?) {
        return stopped_by(transaction, &stored, held).await;
    }
    let mut kept = transaction.begin().await?;
    let read_id: i64 = sqlx::query_scalar(READ_KEPT)
        .bind(run.repair_id)
        .bind(&run.watermark)
        .bind(run.cut_off)
        .bind(&read.vector)
        .bind(&read.snapshot_xmin)
        .bind(read.scan.as_ref().map(|scan| scan.lines_not_of_their_entry))
        .bind(read.scan.as_ref().map(|scan| scan.lines_unseen))
        .bind(read.scan.as_ref().map(|scan| scan.findings_unsettled))
        .bind(read.scan.is_some())
        .bind(complete)
        .bind(&read.failure)
        .bind(read.read_at)
        .fetch_one(&mut *kept)
        .await?;
    let earlier: Option<EarlierRow> = if complete {
        sqlx::query_as(EARLIER_COMPLETE)
            .bind(run.repair_id)
            .bind(read_id)
            .fetch_optional(&mut *kept)
            .await?
    } else {
        None
    };
    let reached = match (earlier, &read.vector) {
        (Some(earlier), Some(now)) if earlier.vector == *now => {
            sqlx::query(MOVED_TO)
                .bind(run.repair_id)
                .bind("CONFIRMED")
                .execute(&mut *kept)
                .await?;
            let pending =
                checkpoint_state::written_by_the_repair(&mut kept, &stored, stored.unmoved())
                    .await?;
            sqlx::query(REBOUND)
                .bind(run.repair_id)
                .bind(pending.revision)
                .execute(&mut *kept)
                .await?;
            sqlx::query(CANDIDATE)
                .bind(run.repair_id)
                .bind(earlier.read_id)
                .bind(read_id)
                .bind(now)
                .bind(pending.revision)
                .execute(&mut *kept)
                .await?;
            RepairRun::Confirmed
        }
        (Some(_), Some(_)) => {
            sqlx::query(MOVED_TO)
                .bind(run.repair_id)
                .bind("READS_DIFFER")
                .execute(&mut *kept)
                .await?;
            let differing =
                checkpoint_state::written_by_the_repair(&mut kept, &stored, stored.unmoved())
                    .await?;
            sqlx::query(REBOUND)
                .bind(run.repair_id)
                .bind(differing.revision)
                .execute(&mut *kept)
                .await?;
            RepairRun::ReadsDiffer
        }
        _ => {
            sqlx::query(READ_AGAIN)
                .bind(run.repair_id)
                .bind(&read.failure)
                .bind(complete)
                .execute(&mut *kept)
                .await?;
            RepairRun::Reading
        }
    };
    if let Some(held) = held_by(generation_held_now(&mut kept).await?) {
        kept.rollback().await?;
        return stopped_by(transaction, &stored, held).await;
    }
    kept.commit().await?;
    transaction.commit().await?;
    match reached {
        RepairRun::Confirmed => warn!(
            repair_id = run.repair_id,
            "Two complete reads of the candidate of the checkpoint of the bank balance agree, so the candidate waits for the approval of a person"
        ),
        RepairRun::ReadsDiffer => error!(
            repair_id = run.repair_id,
            "Two complete reads of the candidate of the checkpoint of the bank balance differ, so both are kept and an incident is open until a person disposes of them"
        ),
        _ if !complete => warn!(
            repair_id = run.repair_id,
            failure = read.failure.as_deref(),
            "A read of the candidate of the checkpoint of the bank balance was not complete, so it is kept and the candidate is read again"
        ),
        _ => {}
    }
    Ok(reached)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sqlx::postgres::PgConnectOptions;
    use tokio::net::TcpListener;

    use super::connected;

    #[tokio::test]
    async fn a_connection_of_its_own_that_the_database_never_answers_fails_within_its_wait() {
        let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = silent.local_addr().unwrap().port();
        let _held = tokio::spawn(async move {
            let mut accepted = Vec::new();
            loop {
                accepted.push(silent.accept().await.unwrap());
            }
        });
        let options = PgConnectOptions::new().host("127.0.0.1").port(port);

        let waited = tokio::time::timeout(
            Duration::from_secs(5),
            connected(&options, Duration::from_millis(200)),
        )
        .await;

        assert!(matches!(waited, Ok(Err(_))));
    }
}
