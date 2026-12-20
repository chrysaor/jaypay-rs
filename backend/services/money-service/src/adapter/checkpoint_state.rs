use sqlx::{FromRow, PgConnection};
use tracing::{error, warn};

use super::checkpoint::Failed;
use crate::domain::checkpoint::{ALGORITHM_VERSION, Eligibility, Facts, Incident, Standing, Stop};

const FINDINGS_UNSETTLED: &str = "\
SELECT count(*) FROM bank_balance_integrity_finding found \
WHERE NOT EXISTS (SELECT 1 FROM bank_balance_integrity_event event \
  WHERE event.finding_id = found.finding_id AND event.closes)";

const REPAIRS: &str = "\
SELECT EXISTS (SELECT 1 FROM bank_balance_checkpoint_repair \
    WHERE ended_at IS NULL AND state = 'READS_DIFFER') AS reads_differ, \
  EXISTS (SELECT 1 FROM bank_balance_checkpoint_repair \
    WHERE ended_at IS NULL AND state = 'CONFIRMED') AS candidate_confirmed";

const STATE: &str = "\
SELECT revision, eligibility, head_checkpoint_id, generation_id, history_stopped, \
  quarantined_from_checkpoint_id, head_standing, verification_owed_for_checkpoint_id, lines_unseen \
FROM bank_balance_checkpoint_state";

const WRITTEN: &str = "\
UPDATE bank_balance_checkpoint_state SET head_checkpoint_id = $2, generation_id = $3, \
  algorithm_version = $4, eligibility = $5, history_stopped = $6, \
  quarantined_from_checkpoint_id = $7, head_standing = $8, \
  verification_owed_for_checkpoint_id = $9, lines_unseen = $10, \
  verification_owed_since = CASE WHEN $9::bigint IS NULL THEN NULL \
    ELSE coalesce(verification_owed_since, now()) END, \
  revision = revision + 1, changed_at = now() \
WHERE revision = $1";

const SUPERSEDED: &str = "\
UPDATE bank_balance_checkpoint_repair SET state = 'SUPERSEDED', superseded_why = $1, \
  changed_at = now(), ended_at = now() \
WHERE ended_at IS NULL AND state IN ('LOCATING', 'READING', 'CONFIRMED') \
RETURNING repair_id";

#[derive(FromRow)]
struct RepairsRow {
    reads_differ: bool,
    candidate_confirmed: bool,
}

#[derive(FromRow)]
struct StateRow {
    revision: i64,
    eligibility: String,
    head_checkpoint_id: Option<i64>,
    generation_id: Option<i64>,
    history_stopped: Option<String>,
    quarantined_from_checkpoint_id: Option<i64>,
    head_standing: String,
    verification_owed_for_checkpoint_id: Option<i64>,
    lines_unseen: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stored {
    pub(super) revision: i64,
    pub(super) eligibility: Eligibility,
    pub(super) head: Option<i64>,
    pub(super) generation_id: Option<i64>,
    pub(super) facts: Facts,
    pub(super) findings_read: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Moved {
    pub(super) head: Option<i64>,
    pub(super) generation_id: Option<i64>,
    pub(super) facts: Facts,
    pub(super) findings_added: u64,
}

type Columns = (
    Option<i64>,
    Option<i64>,
    Eligibility,
    Option<Stop>,
    Option<i64>,
    Standing,
    Option<i64>,
    i64,
);

impl Stored {
    fn columns(&self) -> Columns {
        (
            self.head,
            self.generation_id,
            self.eligibility,
            self.facts.stopped,
            self.facts.quarantined_from,
            self.facts.standing,
            self.facts.verification_owed_for,
            self.facts.incident.lines_unseen,
        )
    }

    pub(super) fn unmoved(&self) -> Moved {
        Moved {
            head: self.head,
            generation_id: self.generation_id,
            facts: self.facts,
            findings_added: 0,
        }
    }
}

async fn findings_unsettled(connection: &mut PgConnection) -> Result<Option<i64>, Failed> {
    sqlx::query("SAVEPOINT findings_unsettled")
        .execute(&mut *connection)
        .await?;
    match sqlx::query_scalar(FINDINGS_UNSETTLED)
        .fetch_one(&mut *connection)
        .await
    {
        Ok(unsettled) => {
            sqlx::query("RELEASE SAVEPOINT findings_unsettled")
                .execute(&mut *connection)
                .await?;
            Ok(Some(unsettled))
        }
        Err(failure) => {
            sqlx::query("ROLLBACK TO SAVEPOINT findings_unsettled")
                .execute(&mut *connection)
                .await?;
            error!(
                error = %failure,
                "The integrity findings of the bank balance were not read, so the state of the checkpoint keeps the findings it last published"
            );
            Ok(None)
        }
    }
}

async fn repairs(connection: &mut PgConnection) -> Result<RepairsRow, Failed> {
    Ok(sqlx::query_as(REPAIRS).fetch_one(connection).await?)
}

pub(super) async fn read(connection: &mut PgConnection) -> Result<Stored, Failed> {
    let row: StateRow = sqlx::query_as(STATE).fetch_one(&mut *connection).await?;
    let eligibility = Eligibility::named(&row.eligibility)
        .ok_or_else(|| Failed(format!("eligibility {}", row.eligibility)))?;
    let unsettled = findings_unsettled(&mut *connection).await?;
    let repairs = repairs(&mut *connection).await?;
    let stopped = row
        .history_stopped
        .as_deref()
        .map(|name| Stop::named(name).ok_or_else(|| Failed(format!("stop {name}"))))
        .transpose()?;
    Ok(Stored {
        revision: row.revision,
        eligibility,
        head: row.head_checkpoint_id,
        generation_id: row.generation_id,
        facts: Facts {
            stopped,
            quarantined_from: row.quarantined_from_checkpoint_id,
            incident: Incident {
                lines_unseen: row.lines_unseen,
                findings_unsettled: unsettled
                    .unwrap_or(i64::from(eligibility == Eligibility::IntegrityFinding)),
                reads_differ: repairs.reads_differ,
            },
            candidate_confirmed: repairs.candidate_confirmed,
            standing: Standing::named(&row.head_standing)
                .ok_or_else(|| Failed(format!("standing {}", row.head_standing)))?,
            verification_owed_for: row.verification_owed_for_checkpoint_id,
        },
        findings_read: unsettled.is_some(),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Writer {
    Repair,
    Other,
}

pub(super) async fn written(
    connection: &mut PgConnection,
    before: &Stored,
    moved: Moved,
    why: &str,
) -> Result<Stored, Failed> {
    stored(connection, before, moved, why, Writer::Other).await
}

pub(super) async fn written_by_the_repair(
    connection: &mut PgConnection,
    before: &Stored,
    moved: Moved,
) -> Result<Stored, Failed> {
    stored(connection, before, moved, "REPAIR", Writer::Repair).await
}

async fn stored(
    connection: &mut PgConnection,
    before: &Stored,
    moved: Moved,
    why: &str,
    writer: Writer,
) -> Result<Stored, Failed> {
    let findings_added = moved.findings_added;
    let unsettled = if before.findings_read {
        findings_unsettled(&mut *connection).await?
    } else {
        None
    };
    let mut facts = moved.facts.with_incident(Incident {
        lines_unseen: moved.facts.incident.lines_unseen,
        findings_unsettled: unsettled.unwrap_or_else(|| {
            before
                .facts
                .incident
                .findings_unsettled
                .saturating_add(i64::try_from(moved.findings_added).unwrap_or(i64::MAX))
        }),
        reads_differ: repairs(&mut *connection).await?.reads_differ,
    });
    let bound_elsewhere = moved.head != before.head
        || moved.generation_id != before.generation_id
        || facts.quarantined_from != before.facts.quarantined_from;
    let derived = |facts: Facts| Stored {
        revision: before.revision,
        eligibility: facts.eligibility(),
        head: moved.head,
        generation_id: moved.generation_id,
        facts,
        findings_read: unsettled.is_some(),
    };
    facts.candidate_confirmed = repairs(&mut *connection).await?.candidate_confirmed;
    let moves_the_revision = derived(facts).columns() != before.columns();
    if bound_elsewhere || !facts.repairs() || (writer == Writer::Other && moves_the_revision) {
        let superseded: Vec<i64> = sqlx::query_scalar(SUPERSEDED)
            .bind(why)
            .fetch_all(&mut *connection)
            .await?;
        if !superseded.is_empty() {
            warn!(
                repairs = ?superseded,
                why,
                "The repair of the checkpoint of the bank balance no longer fits the state of the chain, so it is superseded and starts again at the next look"
            );
            facts.candidate_confirmed = repairs(&mut *connection).await?.candidate_confirmed;
        }
    }
    let after = derived(facts);
    if after.columns() == before.columns() && findings_added == 0 {
        return Ok(after);
    }
    let changed = sqlx::query(WRITTEN)
        .bind(before.revision)
        .bind(after.head)
        .bind(after.generation_id)
        .bind(ALGORITHM_VERSION)
        .bind(after.eligibility.name())
        .bind(facts.stopped.map(|stop| stop.eligibility().name()))
        .bind(facts.quarantined_from)
        .bind(facts.standing.eligibility().name())
        .bind(facts.verification_owed_for)
        .bind(facts.incident.lines_unseen)
        .execute(connection)
        .await?
        .rows_affected();
    if changed != 1 {
        return Err(Failed(format!(
            "the state of the checkpoint is no longer at revision {}",
            before.revision
        )));
    }
    Ok(Stored {
        revision: before.revision + 1,
        ..after
    })
}
