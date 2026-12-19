use std::time::Duration;

use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection, Postgres, Transaction};
use time::OffsetDateTime;
use tracing::{error, info, warn};

use crate::{
    adapter::{
        checkpoint::{Failed, FoundBy, findings_kept, unseen_after_the_scan},
        checkpoint_state::{self, Moved, Stored},
        sum_verification::{
            Fence, LEDGER_CLOSED_AT_A_CHECKPOINT, lock_of_the_comparison, waited_too_long,
        },
    },
    domain::checkpoint::{Eligibility, Facts, Incident, LedgerVector, Lineage, Verdict},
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
  coalesce(array_agg(line_id ORDER BY line_id) FILTER (WHERE ordinal <= $1), '{}') AS line_ids, \
  count(*) AS unseen, (SELECT revision FROM bank_balance_checkpoint_state) AS revision \
FROM (SELECT line.line_id, row_number() OVER (ORDER BY line.line_id) AS ordinal \
  FROM ledger_line line \
  JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
  WHERE line.posting_xid IS DISTINCT FROM entry.posting_xid \
    AND NOT EXISTS (SELECT 1 FROM bank_balance_integrity_finding found \
      WHERE found.line_id = line.line_id)) unseen";

const LINEAGE_OF_THE_HEAD: &str = "\
SELECT coalesce(root_checkpoint_id, checkpoint_id) FROM bank_balance_checkpoint WHERE checkpoint_id = $1";

const RECORDED: &str = "\
INSERT INTO bank_balance_checkpoint_verification (checkpoint_id, watermark, cut_off, state, \
  eligibility_before, eligibility_after, kept, counted, lines_not_of_their_entry, scan_failure, \
  snapshot_xmin, failure, started_at, ended_at, lines_unseen) \
SELECT checkpoint_id, watermark, cut_off, $2, $3, $4, summed, $5, $6, $7, $8::text::xid8, $9, $10, \
  greatest(clock_timestamp(), $10), $11 \
FROM bank_balance_checkpoint WHERE checkpoint_id = $1 \
RETURNING verification_id";

const ELIGIBILITY_WRITTEN: &str = "\
UPDATE bank_balance_checkpoint_verification SET eligibility_after = $2 WHERE verification_id = $1";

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

const REVISION_NOW: &str = "SELECT revision FROM bank_balance_checkpoint_state";
const UNSEEN_NOW: &str = "SELECT lines_unseen FROM bank_balance_checkpoint_state";

#[derive(FromRow)]
struct NotOfTheirEntry {
    lines: i64,
    line_ids: Vec<i64>,
    unseen: i64,
    revision: i64,
}

struct Read {
    lineage: Lineage,
    kept: LedgerVector,
    counted: CountedRow,
    scan: Result<NotOfTheirEntry, Failed>,
}

struct Judged {
    scan_current: bool,
    before: Eligibility,
    after: Eligibility,
    stored: Stored,
    moved: Moved,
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
    scan: Option<&NotOfTheirEntry>,
) -> Result<Judged, Failed> {
    let stored = checkpoint_state::read(&mut *connection).await?;
    let unseen_now = stored.facts.incident.lines_unseen;
    let scan = scan.filter(|scan| scan.revision == stored.revision);
    let head = match stored.head {
        Some(head) => Some(Lineage {
            root_checkpoint_id: sqlx::query_scalar(LINEAGE_OF_THE_HEAD)
                .bind(head)
                .fetch_one(&mut *connection)
                .await?,
            checkpoint_id: head,
        }),
        None => None,
    };
    let facts = stored
        .facts
        .after_verification(checkpoint_id, verdict, lineage, head);
    let seen_now = Facts {
        incident: Incident {
            lines_unseen: scan.map_or(unseen_now, |scan| scan.unseen),
            ..facts.incident
        },
        ..facts
    };
    let mut moved = Moved {
        facts,
        ..stored.unmoved()
    };
    moved.facts.incident.lines_unseen = scan.map_or(unseen_now, |scan| {
        unseen_after_the_scan(scan.unseen, &scan.line_ids)
    });
    Ok(Judged {
        scan_current: scan.is_some(),
        before: stored.eligibility,
        after: seen_now.eligibility(),
        stored,
        moved,
    })
}

struct Outcome<'a> {
    verdict: Verdict,
    judged: Option<&'a Judged>,
    counted: Option<&'a CountedRow>,
    lines_not_of_their_entry: Option<i64>,
    scan_failure: Option<String>,
    failure: Option<&'a str>,
    started_at: OffsetDateTime,
    lines_unseen: Option<i64>,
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
        .bind(outcome.lines_unseen)
        .fetch_one(executor)
        .await
}

const DUE: &str = "\
SELECT state.verification_owed_for_checkpoint_id IS NOT NULL \
  OR EXISTS (SELECT 1 FROM bank_balance_sum_verification) \
  AND NOT EXISTS (SELECT 1 FROM bank_balance_checkpoint_verification verified \
    WHERE verified.eligibility_after IS NOT NULL \
      AND verified.started_at >= (SELECT max(ended_at) FROM bank_balance_sum_verification) \
      AND (verified.checkpoint_id = head.checkpoint_id OR head.written_at > verified.ended_at)) \
FROM bank_balance_checkpoint_state state \
LEFT JOIN bank_balance_checkpoint head ON head.checkpoint_id = state.head_checkpoint_id";

const THE_HEAD_NOT_VERIFIED_SINCE_THE_SUMS: &str = "\
SELECT state.verification_owed_for_checkpoint_id IS NOT NULL OR NOT EXISTS (SELECT 1 FROM bank_balance_checkpoint_verification verified \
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

pub(super) struct HeadTiming {
    pub(super) at_most: Duration,
    pub(super) waits_for_a_comparison_for_at_most: Duration,
    pub(super) scans_again_under_the_lock_for_at_most: Duration,
}

pub(super) async fn verify_head(
    database: &Database,
    timing: HeadTiming,
    sums_verified: SumsVerified,
) -> Result<HeadRun, Failed> {
    let HeadTiming {
        at_most,
        waits_for_a_comparison_for_at_most,
        scans_again_under_the_lock_for_at_most,
    } = timing;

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
    let mut read = match read(&mut transaction, checkpoint_id).await {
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
    let mut unseen_at_least = 0;
    if let Ok(scan) = &mut read.scan {
        let revision_now: i64 = sqlx::query_scalar(REVISION_NOW)
            .fetch_one(&mut *transaction)
            .await?;
        if scan.revision != revision_now {
            sqlx::query("SELECT set_config('statement_timeout', $1, true)")
                .bind(
                    scans_again_under_the_lock_for_at_most
                        .as_millis()
                        .to_string(),
                )
                .execute(&mut *transaction)
                .await?;
            match scanned(&mut transaction).await? {
                Ok(again) => *scan = again,
                Err(failure) => {
                    warn!(
                        checkpoint_id,
                        error = %failure.0,
                        "The ledger was not scanned again in time under the lock of the comparison, so the lines the first scan found are written as they were seen"
                    );
                    unseen_at_least = sqlx::query_scalar(UNSEEN_NOW)
                        .fetch_one(&mut *transaction)
                        .await?;
                    scan.revision = revision_now;
                }
            }
            sqlx::query("SELECT set_config('statement_timeout', $1, true)")
                .bind(at_most.as_millis().to_string())
                .execute(&mut *transaction)
                .await?;
        }
    }
    let counted = read.counted.vector();
    let verdict = Verdict::of(read.kept, counted);
    let found = read.scan.as_ref().ok().map(|scan| scan.lines);
    let mut judged = judged(
        &mut transaction,
        checkpoint_id,
        verdict,
        Some(read.lineage),
        read.scan.as_ref().ok(),
    )
    .await?;
    let unseen = &mut judged.moved.facts.incident.lines_unseen;
    *unseen = (*unseen).max(unseen_at_least);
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
            lines_unseen: read.scan.as_ref().ok().map(|scan| {
                if judged.scan_current {
                    judged.moved.facts.incident.lines_unseen
                } else {
                    scan.unseen
                }
            }),
        },
    )
    .await?;
    let mut moved = judged.moved;
    if let Ok(scan) = read.scan.as_ref()
        && judged.scan_current
    {
        moved.findings_added = findings_kept(
            &mut transaction,
            &scan.line_ids,
            FoundBy::Verification(verification_id),
        )
        .await?;
    }
    let written = state_written(&mut transaction, verification_id, &mut judged, moved).await?;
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
        written.facts.incident.holds_lines(),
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
    lines_held: bool,
    judged: &Judged,
) {
    if found > 0 && !lines_held {
        info!(
            checkpoint_id,
            lines = found,
            "Lines of the ledger carry a transaction id other than the one of their entry, and a person settled the finding of each"
        );
    } else if found > 0 {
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
    let mut judged = judged(&mut transaction, checkpoint_id, Verdict::Failed, None, None).await?;
    let verification_id = recorded(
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
            lines_unseen: None,
        },
    )
    .await?;
    let moved = judged.moved;
    state_written(&mut transaction, verification_id, &mut judged, moved).await?;
    transaction.commit().await?;
    Ok(HeadRun::Recorded)
}

async fn state_written(
    connection: &mut PgConnection,
    verification_id: i64,
    judged: &mut Judged,
    moved: Moved,
) -> Result<Stored, Failed> {
    let written =
        checkpoint_state::written(&mut *connection, &judged.stored, moved, "VERIFICATION").await?;
    if written.eligibility != judged.after {
        sqlx::query(ELIGIBILITY_WRITTEN)
            .bind(verification_id)
            .bind(written.eligibility.name())
            .execute(connection)
            .await?;
        judged.after = written.eligibility;
    }
    Ok(written)
}
