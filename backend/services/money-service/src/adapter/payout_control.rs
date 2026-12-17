use std::time::{Duration, Instant};

use jaypay_common::staff::StaffReason;
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::domain::{ControlResult, ControlSeen, PayoutBlockedBy, PayoutGate, RunReason};

const LOCK_NOT_GIVEN: &str = "55P03";
pub const WAIT_OF_A_PAYOUT: Duration = Duration::from_secs(2);
pub const WAIT_OF_A_COMMAND: Duration = Duration::from_secs(5);
pub const STAFF: &str = "STAFF";
const LEDGER: &str = "LEDGER";
const EVIDENCE_GAP: &str = "EVIDENCE_GAP";
const CLOSED: &str = "CLOSED";
const STOP: &str = "STOP";
const LIFT: &str = "LIFT";
pub const OPENED: &str = "OPENED";
pub const OBSERVED: &str = "OBSERVED";
pub const LIFTED: &str = "LIFTED";
pub const STALE_EVIDENCE: &str = "STALE_EVIDENCE";
pub const BLOCK_NOT_OPEN: &str = "BLOCK_NOT_OPEN";
pub const BLOCK_NOT_OF_STAFF: &str = "BLOCK_NOT_OF_STAFF";
pub const BLOCK_NOT_FOUND: &str = "BLOCK_NOT_FOUND";

#[derive(Clone, Copy, Debug, PartialEq, Eq, FromRow)]
pub struct Control {
    pub incarnation: Uuid,
    pub revision: i64,
}

enum Held {
    Row(Control),
    NoRow,
    NotGiven,
}

#[derive(Clone, Copy)]
enum Lock {
    Shared,
    Exclusive,
}

async fn held(
    connection: &mut PgConnection,
    lock: Lock,
    wait: Duration,
) -> Result<Held, sqlx::Error> {
    let asked = Instant::now();
    let wait = wait.max(Duration::from_millis(1));
    wait_at_most(connection, wait).await?;
    let queued = sqlx::query(match lock {
        Lock::Shared => "SELECT pg_advisory_xact_lock_shared(hashtext('payout_control'))",
        Lock::Exclusive => "SELECT pg_advisory_xact_lock(hashtext('payout_control'))",
    })
    .execute(&mut *connection)
    .await;
    if not_given(&queued) {
        return Ok(Held::NotGiven);
    }
    queued?;
    let left = wait
        .saturating_sub(asked.elapsed())
        .max(Duration::from_millis(1));
    wait_at_most(connection, left).await?;
    let row = sqlx::query_as::<_, Control>(match lock {
        Lock::Shared => "SELECT incarnation, revision FROM payout_control FOR SHARE",
        Lock::Exclusive => "SELECT incarnation, revision FROM payout_control FOR UPDATE",
    })
    .fetch_optional(&mut *connection)
    .await;
    if not_given(&row) {
        return Ok(Held::NotGiven);
    }
    let row = row?;
    sqlx::query("SET LOCAL lock_timeout TO DEFAULT")
        .execute(&mut *connection)
        .await?;
    Ok(row.map_or(Held::NoRow, Held::Row))
}

async fn wait_at_most(connection: &mut PgConnection, wait: Duration) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT set_config('lock_timeout', $1, true)")
        .bind(format!("{}ms", wait.as_millis()))
        .execute(&mut *connection)
        .await?;
    Ok(())
}

fn not_given<T>(answer: &Result<T, sqlx::Error>) -> bool {
    matches!(answer, Err(sqlx::Error::Database(refused)) if refused.code().as_deref() == Some(LOCK_NOT_GIVEN))
}

pub async fn gate_until_the_commit(
    connection: &mut PgConnection,
    merchant_id: &str,
) -> Result<PayoutGate, sqlx::Error> {
    match held(connection, Lock::Shared, WAIT_OF_A_PAYOUT).await? {
        Held::Row(_) => {}
        Held::NoRow | Held::NotGiven => return Ok(PayoutGate::NotRead),
    }
    let (enforced, blocked, past, fresh): (bool, bool, bool, bool) = sqlx::query_as(GATE)
        .bind(merchant_id)
        .fetch_one(&mut *connection)
        .await?;
    Ok(match (enforced, blocked, past, fresh) {
        (false, ..) => PayoutGate::NotEnforced,
        (true, true, ..) => PayoutGate::Blocked(PayoutBlockedBy::Block),
        (true, false, true, _) => PayoutGate::Blocked(PayoutBlockedBy::RunPastItsDeadline),
        (true, false, false, false) => PayoutGate::Blocked(PayoutBlockedBy::EvidenceTooOld),
        (true, false, false, true) => PayoutGate::Open,
    })
}

const GATE: &str = "\
SELECT control.enforced_since IS NOT NULL, \
  EXISTS (SELECT 1 FROM payout_block \
    WHERE closed_at IS NULL AND (scope = 'GLOBAL' OR merchant_id = $1)), \
  EXISTS (SELECT 1 FROM ledger_reconciliation_run \
    WHERE outcome = 'RUNNING' AND reason = 'SCHEDULED' AND deadline_at < clock_timestamp()), \
  COALESCE((SELECT max(read_at) FROM ledger_reconciliation_run \
    WHERE outcome = 'COMPLETED' AND observed_incarnation = control.incarnation) \
    >= clock_timestamp() - make_interval(secs => control.evidence_max_age_seconds), false) \
FROM payout_control control";

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Receipt {
    pub operation: String,
    pub fingerprint: String,
    pub block_id: Option<i64>,
    pub outcome: String,
    pub incarnation: Uuid,
    pub revision: i64,
    pub scope: Option<String>,
    pub merchant_id: Option<String>,
    pub cause: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Commanded {
    Answered(Receipt),
    OtherContent,
    NotCommitted,
    NoControl,
}

pub struct Stop<'a> {
    pub key: &'a str,
    pub merchant_id: Option<&'a str>,
    pub by: &'a StaffReason,
}

pub struct Lift<'a> {
    pub key: &'a str,
    pub block_id: i64,
    pub seen: Control,
    pub by: &'a StaffReason,
}

fn by(staff: &StaffReason) -> serde_json::Value {
    json!({
        "staff": staff.staff,
        "reasonCode": staff.code,
        "reason": staff.note,
        "reference": staff.reference,
    })
}

impl Stop<'_> {
    fn fingerprint(&self) -> String {
        json!({ "operation": STOP, "merchantId": self.merchant_id, "by": by(self.by) }).to_string()
    }
}

impl Lift<'_> {
    fn fingerprint(&self) -> String {
        json!({
            "operation": LIFT,
            "blockId": self.block_id,
            "incarnation": self.seen.incarnation.to_string(),
            "revision": self.seen.revision,
            "by": by(self.by),
        })
        .to_string()
    }
}

async fn receipt_of(
    connection: &mut PgConnection,
    key: &str,
) -> Result<Option<Receipt>, sqlx::Error> {
    sqlx::query_as(
        "SELECT command.operation, command.fingerprint, command.block_id, command.outcome, \
           command.incarnation, command.revision, block.scope, block.merchant_id, block.cause \
         FROM payout_control_command command \
         LEFT JOIN payout_block block ON block.block_id = command.block_id \
         WHERE command.command_key = $1",
    )
    .bind(key)
    .fetch_optional(&mut *connection)
    .await
}

fn repeated(receipt: Receipt, fingerprint: &str) -> Commanded {
    if receipt.fingerprint == fingerprint {
        Commanded::Answered(receipt)
    } else {
        Commanded::OtherContent
    }
}

async fn commanded_alone(
    connection: &mut PgConnection,
    key: &str,
    fingerprint: &str,
) -> Result<Result<Control, Commanded>, sqlx::Error> {
    if let Some(receipt) = receipt_of(connection, key).await? {
        return Ok(Err(repeated(receipt, fingerprint)));
    }
    let control = match held(connection, Lock::Exclusive, WAIT_OF_A_COMMAND).await? {
        Held::Row(control) => control,
        Held::NoRow => return Ok(Err(Commanded::NoControl)),
        Held::NotGiven => return Ok(Err(Commanded::NotCommitted)),
    };
    Ok(match receipt_of(connection, key).await? {
        Some(receipt) => Err(repeated(receipt, fingerprint)),
        None => Ok(control),
    })
}

async fn raised(connection: &mut PgConnection) -> Result<Control, sqlx::Error> {
    sqlx::query_as(
        "UPDATE payout_control SET revision = revision + 1, changed_at = now() \
         RETURNING incarnation, revision",
    )
    .fetch_one(&mut *connection)
    .await
}

struct Kept<'a> {
    key: &'a str,
    operation: &'static str,
    fingerprint: &'a str,
    by: &'a StaffReason,
    block_id: Option<i64>,
    outcome: &'static str,
    at: Control,
}

async fn keep(connection: &mut PgConnection, kept: Kept<'_>) -> Result<Commanded, sqlx::Error> {
    sqlx::query(
        "INSERT INTO payout_control_command \
         (command_key, operation, fingerprint, staff, reason_code, reason, reference, block_id, \
          outcome, incarnation, revision, answered_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, now())",
    )
    .bind(kept.key)
    .bind(kept.operation)
    .bind(kept.fingerprint)
    .bind(&kept.by.staff)
    .bind(kept.by.code)
    .bind(&kept.by.note)
    .bind(&kept.by.reference)
    .bind(kept.block_id)
    .bind(kept.outcome)
    .bind(kept.at.incarnation)
    .bind(kept.at.revision)
    .execute(&mut *connection)
    .await?;
    if let (Some(block_id), OPENED | OBSERVED | LIFTED) = (kept.block_id, kept.outcome) {
        sqlx::query(
            "INSERT INTO payout_block_event \
             (block_id, kind, incarnation, revision, command_key, occurred_at) \
             VALUES ($1, $2, $3, $4, $5, now())",
        )
        .bind(block_id)
        .bind(kept.outcome)
        .bind(kept.at.incarnation)
        .bind(kept.at.revision)
        .bind(kept.key)
        .execute(&mut *connection)
        .await?;
    }
    Ok(match receipt_of(connection, kept.key).await? {
        Some(receipt) => Commanded::Answered(receipt),
        None => Commanded::NotCommitted,
    })
}

pub async fn stop(
    connection: &mut PgConnection,
    stop: &Stop<'_>,
) -> Result<Commanded, sqlx::Error> {
    let fingerprint = stop.fingerprint();
    if let Err(answer) = commanded_alone(connection, stop.key, &fingerprint).await? {
        return Ok(answer);
    }
    let open: Option<i64> = sqlx::query_scalar(
        "SELECT block_id FROM payout_block \
         WHERE closed_at IS NULL AND cause = 'STAFF' AND merchant_id IS NOT DISTINCT FROM $1",
    )
    .bind(stop.merchant_id)
    .fetch_optional(&mut *connection)
    .await?;
    let at = raised(connection).await?;
    let (block_id, outcome) = match open {
        Some(block_id) => {
            sqlx::query(
                "UPDATE payout_block SET last_observed_incarnation = $2, last_observed_revision = $3 \
                 WHERE block_id = $1 AND closed_at IS NULL",
            )
            .bind(block_id)
            .bind(at.incarnation)
            .bind(at.revision)
            .execute(&mut *connection)
            .await?;
            (block_id, OBSERVED)
        }
        None => {
            let block_id = sqlx::query_scalar(
                "INSERT INTO payout_block (scope, merchant_id, cause, opened_incarnation, opened_at, \
                   opened_revision, last_observed_incarnation, last_observed_revision) \
                 VALUES (CASE WHEN $1::text IS NULL THEN 'GLOBAL' ELSE 'MERCHANT' END, $1, 'STAFF', \
                   $2, now(), $3, $2, $3) \
                 RETURNING block_id",
            )
            .bind(stop.merchant_id)
            .bind(at.incarnation)
            .bind(at.revision)
            .fetch_one(&mut *connection)
            .await?;
            (block_id, OPENED)
        }
    };
    keep(
        connection,
        Kept {
            key: stop.key,
            operation: STOP,
            fingerprint: &fingerprint,
            by: stop.by,
            block_id: Some(block_id),
            outcome,
            at,
        },
    )
    .await
}

pub async fn lift(
    connection: &mut PgConnection,
    lift: &Lift<'_>,
) -> Result<Commanded, sqlx::Error> {
    let fingerprint = lift.fingerprint();
    let control = match commanded_alone(connection, lift.key, &fingerprint).await? {
        Ok(control) => control,
        Err(answer) => return Ok(answer),
    };
    let block: Option<(String, bool)> =
        sqlx::query_as("SELECT cause, closed_at IS NULL FROM payout_block WHERE block_id = $1")
            .bind(lift.block_id)
            .fetch_optional(&mut *connection)
            .await?;
    let refused = match block {
        None => Some((None, BLOCK_NOT_FOUND)),
        Some((cause, _)) if cause != STAFF => Some((Some(lift.block_id), BLOCK_NOT_OF_STAFF)),
        Some((_, false)) => Some((Some(lift.block_id), BLOCK_NOT_OPEN)),
        Some(_) if lift.seen != control => Some((Some(lift.block_id), STALE_EVIDENCE)),
        Some(_) => None,
    };
    let (block_id, outcome, at) = match refused {
        Some((block_id, outcome)) => (block_id, outcome, control),
        None => {
            let at = raised(connection).await?;
            sqlx::query(
                "UPDATE payout_block SET closed_at = now(), closed_incarnation = $2, closed_revision = $3 \
                 WHERE block_id = $1 AND closed_at IS NULL",
            )
            .bind(lift.block_id)
            .bind(at.incarnation)
            .bind(at.revision)
            .execute(&mut *connection)
            .await?;
            (Some(lift.block_id), LIFTED, at)
        }
    };
    keep(
        connection,
        Kept {
            key: lift.key,
            operation: LIFT,
            fingerprint: &fingerprint,
            by: lift.by,
            block_id,
            outcome,
            at,
        },
    )
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct OpenBlock {
    pub block_id: i64,
    pub scope: String,
    pub merchant_id: Option<String>,
    pub cause: String,
    pub opened_at: OffsetDateTime,
    pub opened_revision: i64,
    pub last_observed_revision: i64,
    pub staff: Option<String>,
    pub reason_code: Option<String>,
    pub reason: Option<String>,
    pub reference: Option<String>,
}

#[derive(Clone, Copy, Debug, FromRow)]
pub struct ControlRead {
    pub incarnation: Uuid,
    pub revision: i64,
    pub enforced_since: Option<OffsetDateTime>,
    pub evidence_max_age_seconds: Option<i32>,
    pub evidence_read_at: Option<OffsetDateTime>,
    pub runs_past_their_deadline: i64,
}

pub async fn read(
    connection: &mut PgConnection,
) -> Result<Option<(ControlRead, Vec<OpenBlock>)>, sqlx::Error> {
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *connection)
        .await?;
    let Some(control) = sqlx::query_as::<_, ControlRead>(
        "SELECT control.incarnation, control.revision, control.enforced_since, control.evidence_max_age_seconds, \
           (SELECT max(read_at) FROM ledger_reconciliation_run \
              WHERE outcome = 'COMPLETED' AND observed_incarnation = control.incarnation) AS evidence_read_at, \
           (SELECT count(*) FROM ledger_reconciliation_run \
              WHERE outcome = 'RUNNING' AND reason = 'SCHEDULED' AND deadline_at < clock_timestamp()) AS runs_past_their_deadline \
         FROM payout_control control",
    )
    .fetch_optional(&mut *connection)
    .await?
    else {
        return Ok(None);
    };
    let blocks = sqlx::query_as(
        "SELECT block.block_id, block.scope, block.merchant_id, block.cause, block.opened_at, \
           block.opened_revision, block.last_observed_revision, \
           command.staff, command.reason_code, command.reason, command.reference \
         FROM payout_block block \
         LEFT JOIN payout_block_event opened \
           ON opened.block_id = block.block_id AND opened.kind = 'OPENED' \
         LEFT JOIN payout_control_command command ON command.command_key = opened.command_key \
         WHERE block.closed_at IS NULL \
         ORDER BY block.block_id",
    )
    .fetch_all(&mut *connection)
    .await?;
    Ok(Some((control, blocks)))
}

pub enum Changing {
    Held(Control),
    NotHeld,
}

pub async fn changing(
    connection: &mut PgConnection,
    wait: Duration,
) -> Result<Changing, sqlx::Error> {
    Ok(match held(connection, Lock::Exclusive, wait).await? {
        Held::Row(control) => Changing::Held(control),
        Held::NoRow | Held::NotGiven => Changing::NotHeld,
    })
}

pub async fn seen(connection: &mut PgConnection) -> Result<Option<ControlSeen>, sqlx::Error> {
    let control = sqlx::query_as::<_, Control>("SELECT incarnation, revision FROM payout_control")
        .fetch_optional(&mut *connection)
        .await?;
    Ok(control.map(|control| ControlSeen {
        incarnation: control.incarnation,
        revision: control.revision,
    }))
}

pub async fn run_completed(
    connection: &mut PgConnection,
    control: Control,
    run_id: i64,
    result: ControlResult,
    seen: Option<ControlSeen>,
) -> Result<(), sqlx::Error> {
    let found = result == ControlResult::Mismatch;
    let gap = match seen {
        Some(seen) if result != ControlResult::Incomplete => {
            gap_seen_by(connection, control, seen).await?
        }
        _ => None,
    };
    if !found && gap.is_none() {
        return Ok(());
    }
    let control = raised(connection).await?;
    if found {
        observed_by_a_run(connection, control, LEDGER, run_id).await?;
    }
    if let Some(block_id) = gap {
        sqlx::query(
            "UPDATE payout_block SET closed_incarnation = $2, closed_revision = $3, closed_at = clock_timestamp() \
             WHERE block_id = $1",
        )
        .bind(block_id)
        .bind(control.incarnation)
        .bind(control.revision)
        .execute(&mut *connection)
        .await?;
        event_of_a_run(connection, block_id, CLOSED, control, run_id).await?;
    }
    Ok(())
}

pub async fn run_not_read(
    connection: &mut PgConnection,
    run_id: i64,
    reason: RunReason,
) -> Result<(), sqlx::Error> {
    if reason != RunReason::Scheduled {
        return Ok(());
    }
    let control = raised(connection).await?;
    observed_by_a_run(connection, control, EVIDENCE_GAP, run_id).await
}

async fn gap_seen_by(
    connection: &mut PgConnection,
    control: Control,
    seen: ControlSeen,
) -> Result<Option<i64>, sqlx::Error> {
    if seen.incarnation != control.incarnation {
        return Ok(None);
    }
    sqlx::query_scalar(
        "SELECT block_id FROM payout_block \
         WHERE closed_at IS NULL AND scope = 'GLOBAL' AND cause = 'EVIDENCE_GAP' \
           AND last_observed_incarnation = $1 AND last_observed_revision <= $2",
    )
    .bind(seen.incarnation)
    .bind(seen.revision)
    .fetch_optional(&mut *connection)
    .await
}

async fn observed_by_a_run(
    connection: &mut PgConnection,
    control: Control,
    cause: &str,
    run_id: i64,
) -> Result<(), sqlx::Error> {
    let open: Option<i64> = sqlx::query_scalar(
        "UPDATE payout_block SET last_observed_incarnation = $2, last_observed_revision = $3 \
         WHERE closed_at IS NULL AND scope = 'GLOBAL' AND cause = $1 RETURNING block_id",
    )
    .bind(cause)
    .bind(control.incarnation)
    .bind(control.revision)
    .fetch_optional(&mut *connection)
    .await?;
    let (block_id, kind) = match open {
        Some(block_id) => (block_id, OBSERVED),
        None => {
            let block_id: i64 = sqlx::query_scalar(
                "INSERT INTO payout_block (scope, cause, opened_incarnation, opened_at, opened_revision, \
                   last_observed_incarnation, last_observed_revision) \
                 VALUES ('GLOBAL', $1, $2, clock_timestamp(), $3, $2, $3) RETURNING block_id",
            )
            .bind(cause)
            .bind(control.incarnation)
            .bind(control.revision)
            .fetch_one(&mut *connection)
            .await?;
            (block_id, OPENED)
        }
    };
    event_of_a_run(connection, block_id, kind, control, run_id).await
}

async fn event_of_a_run(
    connection: &mut PgConnection,
    block_id: i64,
    kind: &str,
    control: Control,
    run_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO payout_block_event (block_id, kind, incarnation, revision, run_id, occurred_at) \
         VALUES ($1, $2, $3, $4, $5, clock_timestamp())",
    )
    .bind(block_id)
    .bind(kind)
    .bind(control.incarnation)
    .bind(control.revision)
    .bind(run_id)
    .execute(&mut *connection)
    .await?;
    Ok(())
}

pub async fn corrected(connection: &mut PgConnection) -> Result<i64, sqlx::Error> {
    match held(connection, Lock::Exclusive, WAIT_OF_A_COMMAND).await? {
        Held::Row(_) => Ok(raised(connection).await?.revision),
        Held::NoRow | Held::NotGiven => Err(sqlx::Error::Protocol(
            "the control of the payouts was not held for a correction of the ledger".to_owned(),
        )),
    }
}
