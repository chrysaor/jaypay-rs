use std::time::Duration;

use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection, Postgres, Transaction};
use time::OffsetDateTime;
use tracing::{error, info, warn};

use crate::{
    adapter::{
        checkpoint::{Failed, FoundBy, findings_kept},
        sum_verification::{
            Fence, LEDGER_CLOSED_AT_A_CHECKPOINT, lock_of_the_comparison, waited_too_long,
        },
    },
    domain::checkpoint::{Eligibility, LedgerVector, Lineage, Verdict},
};

const FINDINGS_KEPT_AT_ONCE: i64 = 1000;

const ALONE: &str =
    "SELECT pg_try_advisory_xact_lock(hashtext('bank_balance_checkpoint_verification'))";

const HEAD: &str = "\
SELECT head_checkpoint_id, clock_timestamp() AS started_at FROM bank_balance_checkpoint_state";

const CHECKPOINT: &str = "\
SELECT watermark::text AS watermark, cut_off, summed, \
  coalesce(root_checkpoint_id, checkpoint_id) AS root_checkpoint_id \
FROM bank_balance_checkpoint WHERE checkpoint_id = $1";

const LINES_NOT_OF_THEIR_ENTRY: &str = "\
SELECT (SELECT count(*) FROM ledger_line line \
    JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
    WHERE line.posting_xid IS DISTINCT FROM entry.posting_xid) AS lines, \
  coalesce((SELECT array_agg(line_id ORDER BY line_id) FROM ( \
    SELECT line.line_id FROM ledger_line line \
    JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
    WHERE line.posting_xid IS DISTINCT FROM entry.posting_xid \
      AND NOT EXISTS (SELECT 1 FROM bank_balance_integrity_finding found \
        WHERE found.line_id = line.line_id) \
    ORDER BY line.line_id LIMIT $1) batch), '{}') AS line_ids";

macro_rules! state_with {
    ($findings_open:literal) => {
        concat!(
            "SELECT state.head_checkpoint_id, state.eligibility, state.revision, \
               coalesce(head.root_checkpoint_id, head.checkpoint_id) AS head_root_checkpoint_id, ",
            $findings_open,
            " AS findings_open \
             FROM bank_balance_checkpoint_state state \
             LEFT JOIN bank_balance_checkpoint head ON head.checkpoint_id = state.head_checkpoint_id"
        )
    };
}

const STATE: &str = state_with!("EXISTS (SELECT 1 FROM bank_balance_integrity_finding)");

const STATE_WITHOUT_THE_FINDINGS: &str = state_with!("false");

const STATE_JUDGED: &str = "\
UPDATE bank_balance_checkpoint_state SET eligibility = $2, \
  quarantined_from_checkpoint_id = CASE WHEN $3 THEN least(quarantined_from_checkpoint_id, $4) \
    ELSE quarantined_from_checkpoint_id END, \
  revision = revision + 1, changed_at = now() \
WHERE revision = $1";

const RECORDED: &str = "\
INSERT INTO bank_balance_checkpoint_verification (checkpoint_id, watermark, cut_off, state, \
  eligibility_before, eligibility_after, kept, counted, lines_not_of_their_entry, scan_failure, \
  snapshot_xmin, failure, started_at, ended_at) \
SELECT checkpoint_id, watermark, cut_off, $2, $3, $4, summed, $5, $6, $7, $8::text::xid8, $9, $10, \
  greatest(clock_timestamp(), $10) \
FROM bank_balance_checkpoint WHERE checkpoint_id = $1 \
RETURNING verification_id";

#[derive(FromRow)]
struct HeadRow {
    head_checkpoint_id: Option<i64>,
    started_at: OffsetDateTime,
}

#[derive(FromRow)]
struct CheckpointRow {
    watermark: String,
    cut_off: OffsetDateTime,
    summed: Vec<i64>,
    root_checkpoint_id: i64,
}

#[derive(FromRow)]
struct CountedRow {
    openings: i64,
    remittances: i64,
    payouts: i64,
    other: i64,
    recharges_held: i64,
    entries: i64,
    lines: i64,
    snapshot_xmin: String,
}

impl CountedRow {
    fn vector(&self) -> LedgerVector {
        LedgerVector::from_columns(&[
            self.openings,
            self.remittances,
            self.payouts,
            self.other,
            self.recharges_held,
            self.entries,
            self.lines,
        ])
        .unwrap_or_default()
    }
}

#[derive(FromRow)]
struct NotOfTheirEntry {
    lines: i64,
    line_ids: Vec<i64>,
}

#[derive(FromRow)]
struct StateRow {
    head_checkpoint_id: Option<i64>,
    eligibility: String,
    revision: i64,
    head_root_checkpoint_id: Option<i64>,
    findings_open: bool,
}

struct Read {
    lineage: Lineage,
    kept: LedgerVector,
    counted: CountedRow,
    scan: Result<NotOfTheirEntry, Failed>,
}

struct Judged {
    before: Eligibility,
    after: Eligibility,
}

async fn read(connection: &mut PgConnection, checkpoint_id: i64) -> Result<Read, Failed> {
    let checkpoint: CheckpointRow = sqlx::query_as(CHECKPOINT)
        .bind(checkpoint_id)
        .fetch_one(&mut *connection)
        .await?;
    let kept = LedgerVector::from_columns(&checkpoint.summed)
        .ok_or_else(|| Failed(format!("sums of checkpoint {checkpoint_id}")))?;
    let counted: CountedRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT reference.*, pg_snapshot_xmin(pg_current_snapshot())::text AS snapshot_xmin \
         FROM ({LEDGER_CLOSED_AT_A_CHECKPOINT}) reference"
    )))
    .bind(checkpoint.cut_off)
    .bind(&checkpoint.watermark)
    .fetch_one(&mut *connection)
    .await?;
    let scan = scanned(&mut *connection).await?;
    Ok(Read {
        lineage: Lineage {
            root_checkpoint_id: checkpoint.root_checkpoint_id,
            checkpoint_id,
        },
        kept,
        counted,
        scan,
    })
}

async fn scanned(connection: &mut PgConnection) -> Result<Result<NotOfTheirEntry, Failed>, Failed> {
    sqlx::query("SAVEPOINT lines_not_of_their_entry")
        .execute(&mut *connection)
        .await?;
    match sqlx::query_as(LINES_NOT_OF_THEIR_ENTRY)
        .bind(FINDINGS_KEPT_AT_ONCE)
        .fetch_one(&mut *connection)
        .await
    {
        Ok(found) => {
            sqlx::query("RELEASE SAVEPOINT lines_not_of_their_entry")
                .execute(&mut *connection)
                .await?;
            Ok(Ok(found))
        }
        Err(failure) => {
            sqlx::query("ROLLBACK TO SAVEPOINT lines_not_of_their_entry")
                .execute(&mut *connection)
                .await?;
            Ok(Err(failure.into()))
        }
    }
}

async fn judged(
    connection: &mut PgConnection,
    checkpoint_id: i64,
    verdict: Verdict,
    lineage: Option<Lineage>,
    lines_not_of_their_entry: Option<i64>,
) -> Result<Judged, Failed> {
    let state: StateRow = sqlx::query_as(match lines_not_of_their_entry {
        Some(_) => STATE,
        None => STATE_WITHOUT_THE_FINDINGS,
    })
    .fetch_one(&mut *connection)
    .await?;
    let before = Eligibility::named(&state.eligibility)
        .ok_or_else(|| Failed(format!("eligibility {}", state.eligibility)))?;
    let head = match (state.head_checkpoint_id, state.head_root_checkpoint_id) {
        (Some(checkpoint_id), Some(root_checkpoint_id)) => Some(Lineage {
            root_checkpoint_id,
            checkpoint_id,
        }),
        _ => None,
    };
    let of_the_head = state.head_checkpoint_id == Some(checkpoint_id);
    let held_by_the_head = match (head, lineage) {
        (Some(head), Some(read)) => head.holds(read),
        (_, None) => of_the_head,
        (None, Some(_)) => false,
    };
    let quarantines = verdict == Verdict::Differs && held_by_the_head;
    let after = if held_by_the_head {
        before.after_verification(verdict, of_the_head)
    } else {
        before
    }
    .with_findings_open(
        state.findings_open || lines_not_of_their_entry.is_some_and(|lines| lines > 0),
    );
    if after != before || quarantines {
        let changed = sqlx::query(STATE_JUDGED)
            .bind(state.revision)
            .bind(after.name())
            .bind(quarantines)
            .bind(checkpoint_id)
            .execute(&mut *connection)
            .await?
            .rows_affected();
        if changed != 1 {
            return Err(Failed(format!(
                "the state of the checkpoint is no longer at revision {}",
                state.revision
            )));
        }
    }
    Ok(Judged { before, after })
}

struct Outcome<'a> {
    verdict: Verdict,
    judged: Option<&'a Judged>,
    counted: Option<&'a CountedRow>,
    lines_not_of_their_entry: Option<i64>,
    scan_failure: Option<String>,
    failure: Option<&'a str>,
    started_at: OffsetDateTime,
}

async fn recorded(
    executor: impl sqlx::PgExecutor<'_>,
    checkpoint_id: i64,
    outcome: Outcome<'_>,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(RECORDED)
        .bind(checkpoint_id)
        .bind(outcome.verdict.name())
        .bind(outcome.judged.map(|judged| judged.before.name()))
        .bind(outcome.judged.map(|judged| judged.after.name()))
        .bind(
            outcome
                .counted
                .map(|counted| counted.vector().columns().to_vec()),
        )
        .bind(outcome.lines_not_of_their_entry)
        .bind(outcome.scan_failure)
        .bind(outcome.counted.map(|counted| counted.snapshot_xmin.clone()))
        .bind(outcome.failure)
        .bind(outcome.started_at)
        .fetch_one(executor)
        .await
}

const DUE: &str = "\
SELECT EXISTS (SELECT 1 FROM bank_balance_sum_verification) \
  AND NOT EXISTS (SELECT 1 FROM bank_balance_checkpoint_verification verified \
    WHERE verified.eligibility_after IS NOT NULL \
      AND verified.started_at >= (SELECT max(ended_at) FROM bank_balance_sum_verification) \
      AND (verified.checkpoint_id = head.checkpoint_id OR head.written_at > verified.ended_at)) \
FROM bank_balance_checkpoint_state state \
LEFT JOIN bank_balance_checkpoint head ON head.checkpoint_id = state.head_checkpoint_id";

const THE_HEAD_NOT_VERIFIED_SINCE_THE_SUMS: &str = "\
SELECT NOT EXISTS (SELECT 1 FROM bank_balance_checkpoint_verification verified \
  WHERE verified.eligibility_after IS NOT NULL \
    AND verified.checkpoint_id = state.head_checkpoint_id \
    AND verified.started_at >= (SELECT max(ended_at) FROM bank_balance_sum_verification)) \
FROM bank_balance_checkpoint_state state";

pub(super) async fn due(database: &Database) -> Result<bool, Failed> {
    Ok(sqlx::query_scalar(DUE).fetch_one(database.pool()).await?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SumsVerified {
    Yes,
    NothingKept,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HeadRun {
    Recorded,
    NothingToVerify,
    NotRecorded,
    Superseded,
}

pub(super) async fn verify_head(
    database: &Database,
    at_most: Duration,
    waits_for_a_comparison_for_at_most: Duration,
    sums_verified: SumsVerified,
) -> Result<HeadRun, Failed> {
    let mut transaction = database.begin().await?;
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(at_most.as_millis().to_string())
        .execute(&mut *transaction)
        .await?;
    let alone: bool = sqlx::query_scalar(ALONE)
        .fetch_one(&mut *transaction)
        .await?;
    if !alone
        || (sums_verified == SumsVerified::Yes
            && !sqlx::query_scalar::<_, bool>(THE_HEAD_NOT_VERIFIED_SINCE_THE_SUMS)
                .fetch_one(&mut *transaction)
                .await?)
    {
        transaction.rollback().await?;
        return Ok(HeadRun::NothingToVerify);
    }
    let head: Option<HeadRow> = sqlx::query_as(HEAD)
        .fetch_optional(&mut *transaction)
        .await?;
    let Some((checkpoint_id, started_at)) =
        head.and_then(|head| head.head_checkpoint_id.map(|id| (id, head.started_at)))
    else {
        transaction.rollback().await?;
        return Ok(HeadRun::NothingToVerify);
    };
    savepoint(&mut transaction, "SAVEPOINT the_read").await?;
    let read = match read(&mut transaction, checkpoint_id).await {
        Ok(read) => {
            savepoint(&mut transaction, "RELEASE SAVEPOINT the_read").await?;
            read
        }
        Err(failure) => {
            savepoint(&mut transaction, "ROLLBACK TO SAVEPOINT the_read").await?;
            return not_verified(
                transaction,
                checkpoint_id,
                started_at,
                &failure,
                at_most,
                waits_for_a_comparison_for_at_most,
            )
            .await;
        }
    };
    match lock_of_the_comparison(
        &mut transaction,
        waits_for_a_comparison_for_at_most,
        at_most,
    )
    .await
    {
        Ok(Fence::Ours) => {}
        Ok(Fence::Superseded) => {
            transaction.rollback().await?;
            return Ok(HeadRun::Superseded);
        }
        Err(not_locked) if waited_too_long(&not_locked) => {
            warn!(
                checkpoint_id,
                "The checkpoint of the bank balance was summed again, and the result was not written because a comparison held its lock for too long; it is verified again at the next look"
            );
            transaction.rollback().await?;
            return Ok(HeadRun::NotRecorded);
        }
        Err(not_locked) => return Err(not_locked.into()),
    }
    let counted = read.counted.vector();
    let verdict = Verdict::of(read.kept, counted);
    let found = read.scan.as_ref().ok().map(|scan| scan.lines);
    let judged = judged(
        &mut transaction,
        checkpoint_id,
        verdict,
        Some(read.lineage),
        found,
    )
    .await?;
    let verification_id = recorded(
        &mut *transaction,
        checkpoint_id,
        Outcome {
            verdict,
            judged: Some(&judged),
            counted: Some(&read.counted),
            lines_not_of_their_entry: found,
            scan_failure: read.scan.as_ref().err().map(Failed::reason),
            failure: None,
            started_at,
        },
    )
    .await?;
    if let Ok(scan) = &read.scan {
        findings_kept(
            &mut transaction,
            &scan.line_ids,
            FoundBy::Verification(verification_id),
        )
        .await?;
    }
    transaction.commit().await?;
    if let Err(failure) = &read.scan {
        error!(
            checkpoint_id,
            error = %failure.0,
            "The lines of the ledger were not scanned for a transaction id other than the one of their entry, and the checkpoint was verified without that scan"
        );
    }
    report(
        checkpoint_id,
        verdict,
        &read.kept,
        &counted,
        found.unwrap_or_default(),
        &judged,
    );
    Ok(HeadRun::Recorded)
}

fn report(
    checkpoint_id: i64,
    verdict: Verdict,
    kept: &LedgerVector,
    counted: &LedgerVector,
    found: i64,
    judged: &Judged,
) {
    if found > 0 {
        error!(
            checkpoint_id,
            lines = found,
            eligibility = judged.after.name(),
            "Lines of the ledger carry a transaction id other than the one of their entry, so they were added to an entry after it was posted; the checkpoint is not trusted until a person looks"
        );
    }
    match verdict {
        Verdict::Differs => error!(
            checkpoint_id,
            kept = ?kept,
            counted = ?counted,
            eligibility = judged.after.name(),
            "The checkpoint of the bank balance is not what the ledger closed at its watermark and cut-off sums to"
        ),
        Verdict::Matches | Verdict::Failed => info!(
            checkpoint_id,
            entries = counted.entries,
            lines = counted.lines,
            eligibility = judged.after.name(),
            "Verified the checkpoint of the bank balance against the ledger closed at its watermark and cut-off"
        ),
    }
}

async fn savepoint(connection: &mut PgConnection, statement: &'static str) -> Result<(), Failed> {
    sqlx::query(statement).execute(connection).await?;
    Ok(())
}

async fn not_verified(
    mut transaction: Transaction<'_, Postgres>,
    checkpoint_id: i64,
    started_at: OffsetDateTime,
    failure: &Failed,
    at_most: Duration,
    waits_for_a_comparison_for_at_most: Duration,
) -> Result<HeadRun, Failed> {
    error!(
        checkpoint_id,
        error = %failure.0,
        "The ledger closed at the checkpoint of the bank balance was not summed again, so the checkpoint is not verified"
    );
    let reason = failure.reason();
    match lock_of_the_comparison(
        &mut transaction,
        waits_for_a_comparison_for_at_most,
        at_most,
    )
    .await
    {
        Ok(Fence::Ours) => {}
        Ok(Fence::Superseded) => {
            transaction.rollback().await?;
            return Ok(HeadRun::Superseded);
        }
        Err(not_locked) if waited_too_long(&not_locked) => {
            warn!(
                checkpoint_id,
                "The failure of the verification of the checkpoint of the bank balance was not written because a comparison held its lock for too long; it is verified again at the next look"
            );
            transaction.rollback().await?;
            return Ok(HeadRun::NotRecorded);
        }
        Err(not_locked) => return Err(not_locked.into()),
    }
    let judged = judged(
        &mut transaction,
        checkpoint_id,
        Verdict::Failed,
        None,
        Some(0),
    )
    .await?;
    recorded(
        &mut *transaction,
        checkpoint_id,
        Outcome {
            verdict: Verdict::Failed,
            judged: Some(&judged),
            counted: None,
            lines_not_of_their_entry: None,
            scan_failure: None,
            failure: Some(&reason),
            started_at,
        },
    )
    .await?;
    transaction.commit().await?;
    Ok(HeadRun::Recorded)
}
