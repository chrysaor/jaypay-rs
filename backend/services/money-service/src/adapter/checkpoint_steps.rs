use jaypay_common::database::Database;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use tracing::{error, warn};

use super::{
    checkpoint::{Failed, checkpoint_written, generation_seen_now},
    checkpoint_state::{self, Moved, Stored},
    repair::RepairTiming,
    revision,
    sum_verification::{Fence, lock_of_the_comparison, waited_too_long},
};
use crate::domain::{
    checkpoint::{
        ALGORITHM_VERSION, Boundary, Facts, GenerationSeen, LedgerVector, PostingXid, Standing,
    },
    steps::{Asked, DIGEST_VERSION, FindingEvent, StepAsked, StepRefused, StepSent},
};

const ABANDONED_HISTORY: &str = "ABANDONED_HISTORY";

const RECEIPT: &str = "\
SELECT staff, body_digest, answer FROM bank_balance_checkpoint_request \
WHERE request_id = $1";

const ASKED: &str = "\
INSERT INTO bank_balance_checkpoint_request (request_id, staff, action, target, state_revision, \
  reason, digest_version, body_digest, answer) \
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, '{}'::jsonb)";

const ANSWERED: &str =
    "UPDATE bank_balance_checkpoint_request SET answer = $2 WHERE request_id = $1";

const CANDIDATE_OF_THE_STEP: &str = "\
SELECT candidate.repair_id, candidate.vector, candidate.pending_revision, second.read_at, \
  repair.state, repair.ended_at IS NULL AS open, repair.head_checkpoint_id, repair.generation_id, \
  repair.algorithm_version, repair.watermark::text AS watermark, repair.cut_off, \
  repair.quarantined_from_checkpoint_id, repair.earliest_invalid_checkpoint_id, repair.scope, \
  head.summed AS head_summed, head.watermark::text AS head_watermark, head.cut_off AS head_cut_off, \
  head.generation_id AS head_generation_id, head.algorithm_version AS head_algorithm_version, \
  coalesce(head.root_checkpoint_id, head.checkpoint_id) AS lineage \
FROM bank_balance_checkpoint_candidate candidate \
JOIN bank_balance_checkpoint_repair repair ON repair.repair_id = candidate.repair_id \
JOIN bank_balance_checkpoint_repair_read second ON second.read_id = candidate.second_read_id \
JOIN bank_balance_checkpoint head ON head.checkpoint_id = repair.head_checkpoint_id \
WHERE candidate.candidate_id = $1 \
FOR UPDATE OF repair";

const APPROVED: &str = "\
UPDATE bank_balance_checkpoint_repair SET state = 'APPROVED', changed_at = now(), \
  progressed_at = now(), ended_at = now() \
WHERE repair_id = $1";

const REPLACED: &str = "\
INSERT INTO bank_balance_checkpoint_replacement (candidate_id, request_id, replaced_checkpoint_id, \
  root_checkpoint_id, kept, rebuilt, earliest_invalid_checkpoint_id, scope, staff, reason) \
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING replacement_id";

const RECOUNT_OF_A_REPLACEMENT: &str = "\
INSERT INTO bank_balance_recount_work (replacement_id, reason, generation_id, algorithm_version, \
  first_day, last_day, next_day) \
SELECT $1, 'CHECKPOINT_REPLACED', $2, $3, min(comparison.day), max(comparison.day), min(comparison.day) \
FROM bank_balance_comparison comparison \
JOIN bank_balance_observation original ON original.observation_id = comparison.observation_id \
JOIN bank_balance_checkpoint named ON named.checkpoint_id = original.checkpoint_id \
WHERE comparison.compared_at IS NOT NULL \
  AND original.baseline_generation_id = $2 AND original.algorithm_version = $3 \
  AND coalesce(named.root_checkpoint_id, named.checkpoint_id) = $4 \
  AND ($5::bigint IS NULL OR named.checkpoint_id >= $5) \
HAVING count(*) > 0 \
RETURNING work_id";

const FINDINGS_OF_THE_STEP: &str = "\
SELECT found.finding_id, EXISTS (SELECT 1 FROM bank_balance_integrity_event event \
  WHERE event.finding_id = found.finding_id AND event.closes) AS closed \
FROM bank_balance_integrity_finding found WHERE found.finding_id = ANY($1) \
ORDER BY found.finding_id FOR UPDATE";

const BATCH: &str = "\
INSERT INTO bank_balance_integrity_event_batch (request_id, event, tracked_at, explanation, staff, reason) \
VALUES ($1, $2, $3, $4, $5, $6) RETURNING batch_id";

const EVENTS: &str = "\
INSERT INTO bank_balance_integrity_event (batch_id, finding_id, closes) \
SELECT $1, finding_id, $3 FROM unnest($2::bigint[]) AS finding_id";

const RECOUNT_OF_ACCEPTED_FINDINGS: &str = "\
INSERT INTO bank_balance_recount_work (event_batch_id, reason, generation_id, algorithm_version, \
  first_day, last_day, next_day) \
SELECT $1, 'FINDING_ACCEPTED', $2, $3, min(comparison.day), max(comparison.day), min(comparison.day) \
FROM bank_balance_comparison comparison \
JOIN bank_balance_observation original ON original.observation_id = comparison.observation_id \
WHERE comparison.compared_at IS NOT NULL \
  AND original.baseline_generation_id = $2 AND original.algorithm_version = $3 \
  AND original.cut_off > (SELECT min(entry.recorded_at) FROM bank_balance_integrity_finding found \
    JOIN ledger_entry entry ON entry.entry_key = found.entry_key WHERE found.finding_id = ANY($4)) \
HAVING count(*) > 0 \
RETURNING work_id";

const REPAIR_OF_THE_STEP: &str = "\
SELECT state, ended_at IS NULL AS open FROM bank_balance_checkpoint_repair \
WHERE repair_id = $1 FOR UPDATE";

const DISPOSED: &str = "\
UPDATE bank_balance_checkpoint_repair SET disposition = $2, disposed_by_request_id = $3, \
  changed_at = now(), ended_at = now() \
WHERE repair_id = $1";

const RETIRED: &str = "\
UPDATE bank_balance_generation SET retired_at = coalesce(retired_at, now()) WHERE generation_id = $1";

const RESTARTED: &str = "\
INSERT INTO bank_balance_checkpoint_restart (request_id, stopped, head_checkpoint_id, generation_id, \
  obligation_id, staff, reason) \
VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING restart_id";

const OBLIGATION_OF_THE_STEP: &str = "\
SELECT obligation.reason, obligation.ended_at IS NULL AS open, obligation.generation_id, \
  obligation.algorithm_version, generation.retired_at IS NOT NULL AS retired \
FROM bank_balance_coverage_obligation obligation \
JOIN bank_balance_generation generation ON generation.generation_id = obligation.generation_id \
WHERE obligation.obligation_id = $1 FOR UPDATE OF obligation";

const OBLIGATION_ENDED: &str = "\
UPDATE bank_balance_coverage_obligation SET ended_at = now(), ended_by_request_id = $2 \
WHERE obligation_id = $1";

const LATE_WORK_ABANDONED: &str = "\
UPDATE bank_balance_revision_work SET ended_at = now(), ended_as = 'ABANDONED', \
  ended_by_obligation_id = $1 \
WHERE ended_at IS NULL AND generation_id = $2 AND algorithm_version = $3";

const RECOUNT_WORK_ABANDONED: &str = "\
UPDATE bank_balance_recount_work SET ended_at = now(), ended_as = 'ABANDONED', \
  ended_by_obligation_id = $1 \
WHERE ended_at IS NULL AND generation_id = $2 AND algorithm_version = $3";

#[derive(FromRow)]
struct ReceiptRow {
    staff: String,
    body_digest: String,
    answer: Value,
}

#[derive(FromRow)]
struct CandidateRow {
    repair_id: i64,
    vector: Vec<i64>,
    pending_revision: i64,
    read_at: OffsetDateTime,
    state: String,
    open: bool,
    head_checkpoint_id: i64,
    generation_id: i64,
    algorithm_version: i32,
    watermark: String,
    cut_off: OffsetDateTime,
    quarantined_from_checkpoint_id: i64,
    earliest_invalid_checkpoint_id: Option<i64>,
    scope: Option<String>,
    head_summed: Vec<Option<i64>>,
    head_watermark: String,
    head_cut_off: OffsetDateTime,
    head_generation_id: i64,
    head_algorithm_version: i32,
    lineage: i64,
}

#[derive(FromRow)]
struct FindingRow {
    finding_id: i64,
    closed: bool,
}

#[derive(FromRow)]
struct RepairRow {
    state: String,
    open: bool,
}

#[derive(FromRow)]
struct ObligationRow {
    reason: String,
    open: bool,
    generation_id: i64,
    algorithm_version: i32,
    retired: bool,
}

type Taken = Result<Value, StepRefused>;

pub(super) async fn taken(
    database: &Database,
    timing: RepairTiming,
    asked: &StepAsked,
    sent: &StepSent,
) -> Result<Taken, Failed> {
    let receipt = Asked::of(asked, sent);
    let mut transaction = database.begin().await?;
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
            return Ok(Err(StepRefused::Activated));
        }
        Err(not_locked) if waited_too_long(&not_locked) => {
            transaction.rollback().await?;
            return Ok(Err(StepRefused::Busy));
        }
        Err(not_locked) => return Err(not_locked.into()),
    }
    let kept: Option<ReceiptRow> = sqlx::query_as(RECEIPT)
        .bind(asked.request_id)
        .fetch_optional(&mut *transaction)
        .await?;
    if let Some(kept) = kept {
        transaction.rollback().await?;
        return Ok(if receipt.same_as(&kept.staff, &kept.body_digest) {
            Ok(kept.answer)
        } else {
            Err(StepRefused::RequestReused)
        });
    }
    let stored = checkpoint_state::read(&mut transaction).await?;
    if stored.revision != asked.revision {
        transaction.rollback().await?;
        return Ok(Err(StepRefused::StateMoved));
    }
    sqlx::query(ASKED)
        .bind(asked.request_id)
        .bind(&asked.staff)
        .bind(receipt.step.name())
        .bind(&receipt.target)
        .bind(asked.revision)
        .bind(&asked.reason)
        .bind(DIGEST_VERSION)
        .bind(&receipt.digest)
        .execute(&mut *transaction)
        .await?;
    let done = match sent {
        StepSent::ApproveCandidate { candidate_id } => {
            approved(&mut transaction, asked, &stored, *candidate_id).await?
        }
        StepSent::RecordFindingEvents {
            event,
            finding_ids,
            tracked_at,
            explanation,
        } => {
            recorded(
                &mut transaction,
                asked,
                &stored,
                *event,
                finding_ids,
                tracked_at.as_deref(),
                explanation.as_deref(),
            )
            .await?
        }
        StepSent::DisposeReads {
            repair_id,
            disposition,
        } => disposed(&mut transaction, asked, &stored, *repair_id, disposition).await?,
        StepSent::RestartHistory => restarted(&mut transaction, asked, &stored).await?,
        StepSent::EndObligation { obligation_id } => {
            obligation_ended(&mut transaction, asked, &stored, *obligation_id).await?
        }
    };
    let (after, mut answer) = match done {
        Ok(done) => done,
        Err(refused) => {
            transaction.rollback().await?;
            return Ok(Err(refused));
        }
    };
    if let Value::Object(members) = &mut answer {
        members.insert("requestId".to_owned(), json!(asked.request_id.to_string()));
        members.insert("action".to_owned(), json!(receipt.step.name()));
        members.insert("target".to_owned(), json!(receipt.target));
        members.insert("revision".to_owned(), json!(after.revision));
        members.insert("eligibility".to_owned(), json!(after.eligibility.name()));
    }
    sqlx::query(ANSWERED)
        .bind(asked.request_id)
        .bind(&answer)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    warn!(
        action = receipt.step.name(),
        target = receipt.target,
        staff = asked.staff,
        "A person took a step on the checkpoint of the bank balance"
    );
    Ok(Ok(answer))
}

type Done = Result<(Stored, Value), StepRefused>;

fn whole(columns: &[i64]) -> Result<LedgerVector, Failed> {
    LedgerVector::from_columns(columns)
        .ok_or_else(|| Failed("the vector of the candidate has not seven values".to_owned()))
}

async fn approved(
    connection: &mut PgConnection,
    asked: &StepAsked,
    stored: &Stored,
    candidate_id: i64,
) -> Result<Done, Failed> {
    let Some(candidate): Option<CandidateRow> = sqlx::query_as(CANDIDATE_OF_THE_STEP)
        .bind(candidate_id)
        .fetch_optional(&mut *connection)
        .await?
    else {
        return Ok(Err(StepRefused::NotFound("CANDIDATE_NOT_FOUND")));
    };
    if !candidate.open || candidate.state != "CONFIRMED" {
        return Ok(Err(StepRefused::Conflict("CANDIDATE_NOT_CONFIRMED")));
    }
    let bound = candidate.pending_revision == stored.revision
        && stored.head == Some(candidate.head_checkpoint_id)
        && stored.generation_id == Some(candidate.generation_id)
        && stored.facts.quarantined_from == Some(candidate.quarantined_from_checkpoint_id)
        && candidate.head_generation_id == candidate.generation_id
        && candidate.head_algorithm_version == candidate.algorithm_version
        && candidate.algorithm_version == ALGORITHM_VERSION
        && candidate.head_watermark == candidate.watermark
        && candidate.head_cut_off == candidate.cut_off;
    if !bound {
        return Ok(Err(StepRefused::Conflict("CANDIDATE_NOT_OF_THE_HEAD")));
    }
    if stored.facts.stopped.is_some() || stored.facts.incident.open() {
        return Ok(Err(StepRefused::Conflict("CHECKPOINT_NOT_REPAIRABLE")));
    }
    if generation_seen_now(&mut *connection).await? != GenerationSeen::Same {
        return Ok(Err(StepRefused::Conflict("GENERATION_CHANGED")));
    }
    let vector = whole(&candidate.vector)?;
    let boundary = Boundary {
        watermark: PostingXid::named(&candidate.watermark)
            .ok_or_else(|| Failed(format!("watermark {}", candidate.watermark)))?,
        cut_off: candidate.cut_off,
    };
    sqlx::query(APPROVED)
        .bind(candidate.repair_id)
        .execute(&mut *connection)
        .await?;
    let root = checkpoint_written(
        &mut *connection,
        None,
        boundary,
        candidate.generation_id,
        vector,
        None,
        candidate.read_at,
    )
    .await?;
    let replacement_id: i64 = sqlx::query_scalar(REPLACED)
        .bind(candidate_id)
        .bind(asked.request_id)
        .bind(candidate.head_checkpoint_id)
        .bind(root)
        .bind(&candidate.head_summed)
        .bind(&candidate.vector)
        .bind(candidate.earliest_invalid_checkpoint_id)
        .bind(&candidate.scope)
        .bind(&asked.staff)
        .bind(&asked.reason)
        .fetch_one(&mut *connection)
        .await?;
    let recount: Option<i64> = sqlx::query_scalar(RECOUNT_OF_A_REPLACEMENT)
        .bind(replacement_id)
        .bind(candidate.generation_id)
        .bind(candidate.algorithm_version)
        .bind(candidate.lineage)
        .bind(
            candidate
                .earliest_invalid_checkpoint_id
                .filter(|_| candidate.scope.as_deref() == Some("FROM_STEP")),
        )
        .fetch_optional(&mut *connection)
        .await?;
    let moved = Moved {
        head: Some(root),
        generation_id: Some(candidate.generation_id),
        facts: Facts {
            verification_owed_for: Some(root),
            ..stored.facts.after_a_root(root)
        },
        findings_added: 0,
    };
    let after = checkpoint_state::written(&mut *connection, stored, moved, "APPROVAL").await?;
    warn!(
        candidate_id,
        replaced = candidate.head_checkpoint_id,
        root,
        recount,
        "A person approved the candidate of the checkpoint of the bank balance, so a rebuilt root is the head, its verification is owed and the days it bore on are counted again"
    );
    Ok(Ok((
        after,
        json!({
            "candidateId": candidate_id,
            "replacementId": replacement_id,
            "replacedCheckpointId": candidate.head_checkpoint_id,
            "rootCheckpointId": root,
            "recountWorkId": recount,
        }),
    )))
}

async fn recorded(
    connection: &mut PgConnection,
    asked: &StepAsked,
    stored: &Stored,
    event: FindingEvent,
    finding_ids: &[i64],
    tracked_at: Option<&str>,
    explanation: Option<&str>,
) -> Result<Done, Failed> {
    let found: Vec<FindingRow> = sqlx::query_as(FINDINGS_OF_THE_STEP)
        .bind(finding_ids)
        .fetch_all(&mut *connection)
        .await?;
    if found.len() != finding_ids.len() {
        return Ok(Err(StepRefused::NotFound("FINDING_NOT_FOUND")));
    }
    if found.iter().any(|finding| finding.closed) {
        return Ok(Err(StepRefused::Conflict("FINDING_CLOSED")));
    }
    let batch_id: i64 = sqlx::query_scalar(BATCH)
        .bind(asked.request_id)
        .bind(event.name())
        .bind(tracked_at)
        .bind(explanation)
        .bind(&asked.staff)
        .bind(&asked.reason)
        .fetch_one(&mut *connection)
        .await?;
    let ids: Vec<i64> = found.iter().map(|finding| finding.finding_id).collect();
    sqlx::query(EVENTS)
        .bind(batch_id)
        .bind(&ids)
        .bind(event.closes())
        .execute(&mut *connection)
        .await?;
    let recount: Option<i64> = match (event.closes(), stored.generation_id) {
        (true, Some(generation_id)) => {
            sqlx::query_scalar(RECOUNT_OF_ACCEPTED_FINDINGS)
                .bind(batch_id)
                .bind(generation_id)
                .bind(ALGORITHM_VERSION)
                .bind(&ids)
                .fetch_optional(&mut *connection)
                .await?
        }
        _ => None,
    };
    let after =
        checkpoint_state::written(&mut *connection, stored, stored.unmoved(), "FINDING_EVENTS")
            .await?;
    Ok(Ok((
        after,
        json!({
            "batchId": batch_id,
            "event": event.name(),
            "findingIds": ids,
            "recountWorkId": recount,
        }),
    )))
}

async fn disposed(
    connection: &mut PgConnection,
    asked: &StepAsked,
    stored: &Stored,
    repair_id: i64,
    disposition: &str,
) -> Result<Done, Failed> {
    let Some(repair): Option<RepairRow> = sqlx::query_as(REPAIR_OF_THE_STEP)
        .bind(repair_id)
        .fetch_optional(&mut *connection)
        .await?
    else {
        return Ok(Err(StepRefused::NotFound("REPAIR_NOT_FOUND")));
    };
    if !repair.open || repair.state != "READS_DIFFER" {
        return Ok(Err(StepRefused::Conflict("READS_DO_NOT_DIFFER")));
    }
    sqlx::query(DISPOSED)
        .bind(repair_id)
        .bind(disposition)
        .bind(asked.request_id)
        .execute(&mut *connection)
        .await?;
    let after =
        checkpoint_state::written(&mut *connection, stored, stored.unmoved(), "DISPOSITION")
            .await?;
    warn!(
        repair_id,
        "A person disposed of two reads of the candidate that differ, so neither is used and the next repair reads twice again from the root"
    );
    Ok(Ok((after, json!({ "repairId": repair_id }))))
}

async fn restarted(
    connection: &mut PgConnection,
    asked: &StepAsked,
    stored: &Stored,
) -> Result<Done, Failed> {
    let Some(stopped) = stored.facts.stopped else {
        return Ok(Err(StepRefused::Conflict("HISTORY_NOT_STOPPED")));
    };
    let obligation_id = match stored.generation_id {
        Some(generation_id) => {
            sqlx::query(RETIRED)
                .bind(generation_id)
                .execute(&mut *connection)
                .await?;
            Some(revision::history_abandoned(&mut *connection, generation_id).await?)
        }
        None => None,
    };
    let restart_id: i64 = sqlx::query_scalar(RESTARTED)
        .bind(asked.request_id)
        .bind(stopped.eligibility().name())
        .bind(stored.head)
        .bind(stored.generation_id)
        .bind(obligation_id)
        .bind(&asked.staff)
        .bind(&asked.reason)
        .fetch_one(&mut *connection)
        .await?;
    let moved = Moved {
        head: None,
        generation_id: None,
        facts: Facts {
            stopped: None,
            quarantined_from: None,
            candidate_confirmed: false,
            standing: Standing::Unverified,
            verification_owed_for: None,
            ..stored.facts
        },
        findings_added: 0,
    };
    let after = checkpoint_state::written(&mut *connection, stored, moved, "RESTART").await?;
    error!(
        restart_id,
        stopped = stopped.eligibility().name(),
        retired = stored.generation_id,
        "A person restarted the stopped history of the checkpoint of the bank balance, so its generation is retired and the next comparison that can read the writer builds a new root"
    );
    Ok(Ok((
        after,
        json!({
            "restartId": restart_id,
            "retiredGenerationId": stored.generation_id,
            "obligationId": obligation_id,
        }),
    )))
}

async fn obligation_ended(
    connection: &mut PgConnection,
    asked: &StepAsked,
    stored: &Stored,
    obligation_id: i64,
) -> Result<Done, Failed> {
    let Some(obligation): Option<ObligationRow> = sqlx::query_as(OBLIGATION_OF_THE_STEP)
        .bind(obligation_id)
        .fetch_optional(&mut *connection)
        .await?
    else {
        return Ok(Err(StepRefused::NotFound("OBLIGATION_NOT_FOUND")));
    };
    let endable = obligation.open
        && obligation.reason == ABANDONED_HISTORY
        && obligation.retired
        && stored.generation_id != Some(obligation.generation_id);
    if !endable {
        return Ok(Err(StepRefused::Conflict("OBLIGATION_NOT_ENDABLE")));
    }
    sqlx::query(OBLIGATION_ENDED)
        .bind(obligation_id)
        .bind(asked.request_id)
        .execute(&mut *connection)
        .await?;
    let late = sqlx::query(LATE_WORK_ABANDONED)
        .bind(obligation_id)
        .bind(obligation.generation_id)
        .bind(obligation.algorithm_version)
        .execute(&mut *connection)
        .await?
        .rows_affected();
    let recounts = sqlx::query(RECOUNT_WORK_ABANDONED)
        .bind(obligation_id)
        .bind(obligation.generation_id)
        .bind(obligation.algorithm_version)
        .execute(&mut *connection)
        .await?
        .rows_affected();
    warn!(
        obligation_id,
        late, recounts, "A person ended the coverage of a retired generation of the bank balance"
    );
    Ok(Ok((
        *stored,
        json!({
            "obligationId": obligation_id,
            "lateWorksAbandoned": late,
            "recountWorksAbandoned": recounts,
        }),
    )))
}
