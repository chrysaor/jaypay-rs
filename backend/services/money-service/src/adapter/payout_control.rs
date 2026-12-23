use std::{
    fmt,
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use jaypay_common::staff::StaffReason;
use prometheus_client::{
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{
        MetricType,
        counter::ConstCounter,
        histogram::{Histogram, exponential_buckets},
    },
};
use serde_json::json;
use sqlx::{FromRow, PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::domain::{
    ControlResult, ControlSeen, LiftOf, PayoutBlockedBy, PayoutGate, RECONCILIATION_ALGORITHM,
    RunReason,
};

const LOCK_NOT_GIVEN: &str = "55P03";
pub const WAIT_OF_A_PAYOUT: Duration = Duration::from_secs(2);
pub const WAIT_OF_A_COMMAND: Duration = Duration::from_secs(5);
pub const STAFF: &str = "STAFF";
const LEDGER: &str = "LEDGER";
const EVIDENCE_GAP: &str = "EVIDENCE_GAP";
const CLOSED: &str = "CLOSED";
const STOP: &str = "STOP";
const LIFT: &str = "LIFT";
const LEDGER_LIFT: &str = "LEDGER_LIFT";
const IMPORT: &str = "IMPORT";
const LIFT_GIVEN_UP_AFTER: Duration = Duration::from_secs(60);
pub const OPENED: &str = "OPENED";
pub const OBSERVED: &str = "OBSERVED";
pub const LIFTED: &str = "LIFTED";
pub const STALE_EVIDENCE: &str = "STALE_EVIDENCE";
pub const BLOCK_NOT_OPEN: &str = "BLOCK_NOT_OPEN";
pub const BLOCK_NOT_OF_STAFF: &str = "BLOCK_NOT_OF_STAFF";
pub const BLOCK_NOT_FOUND: &str = "BLOCK_NOT_FOUND";
pub const REQUESTED: &str = "REQUESTED";
pub const MISMATCH_FOUND: &str = "MISMATCH_FOUND";
pub const NOT_PROOF: &str = "NOT_PROOF";
pub const ALGORITHM_NOT_SUPPORTED: &str = "ALGORITHM_NOT_SUPPORTED";
pub const NOT_READ: &str = "NOT_READ";
pub const BLOCK_NOT_OF_LEDGER: &str = "BLOCK_NOT_OF_LEDGER";
pub const HELD_FOR_THE_HANDOVER: &str = "HELD_FOR_THE_HANDOVER";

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
    let row = lock_row(connection, lock, wait).await;
    if not_given(&row) {
        return Ok(Held::NotGiven);
    }
    Ok(row?.map_or(Held::NoRow, Held::Row))
}

async fn lock_row(
    connection: &mut PgConnection,
    lock: Lock,
    wait: Duration,
) -> Result<Option<Control>, sqlx::Error> {
    let asked = Instant::now();
    let wait = wait.max(Duration::from_millis(1));
    wait_at_most(connection, wait).await?;
    sqlx::query(match lock {
        Lock::Shared => "SELECT pg_advisory_xact_lock_shared(hashtext('payout_control'))",
        Lock::Exclusive => "SELECT pg_advisory_xact_lock(hashtext('payout_control'))",
    })
    .execute(&mut *connection)
    .await?;
    let left = wait
        .saturating_sub(asked.elapsed())
        .max(Duration::from_millis(1));
    wait_at_most(connection, left).await?;
    let row = sqlx::query_as::<_, Control>(match lock {
        Lock::Shared => "SELECT incarnation, revision FROM payout_control FOR SHARE",
        Lock::Exclusive => "SELECT incarnation, revision FROM payout_control FOR UPDATE",
    })
    .fetch_optional(&mut *connection)
    .await?;
    sqlx::query("SET LOCAL lock_timeout TO DEFAULT")
        .execute(&mut *connection)
        .await?;
    Ok(row)
}

pub(super) async fn wait_at_most(
    connection: &mut PgConnection,
    wait: Duration,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT set_config('lock_timeout', $1, true)")
        .bind(format!("{}ms", wait.as_millis()))
        .execute(&mut *connection)
        .await?;
    Ok(())
}

fn not_given<T>(answer: &Result<T, sqlx::Error>) -> bool {
    matches!(answer, Err(sqlx::Error::Database(refused)) if refused.code().as_deref() == Some(LOCK_NOT_GIVEN))
}

pub struct Gates {
    answers: [AtomicU64; 6],
    waits: Histogram,
}

pub static GATES: LazyLock<Gates> = LazyLock::new(|| Gates {
    answers: Default::default(),
    waits: Histogram::new(exponential_buckets(0.001, 2.0, 13)),
});

const GATE_ANSWERS: [&str; 6] = [
    "open",
    "not_enforced",
    "block",
    "run_past_its_deadline",
    "evidence_too_old",
    "not_read",
];

impl Gates {
    fn answered(&self, gate: PayoutGate, waited: Duration) {
        let answer = match gate {
            PayoutGate::Open => 0,
            PayoutGate::NotEnforced => 1,
            PayoutGate::Blocked(PayoutBlockedBy::Block) => 2,
            PayoutGate::Blocked(PayoutBlockedBy::RunPastItsDeadline) => 3,
            PayoutGate::Blocked(PayoutBlockedBy::EvidenceTooOld) => 4,
            PayoutGate::NotRead => 5,
        };
        self.answers[answer].fetch_add(1, Ordering::Relaxed);
        self.waits.observe(waited.as_secs_f64());
    }

    pub fn encode(&self, encoder: &mut DescriptorEncoder) -> Result<(), fmt::Error> {
        let mut answers = encoder.encode_descriptor(
            "jaypay_payout_gate_answers",
            "New payout entries asked of this instance, by what the control of the payouts answered",
            None,
            MetricType::Counter,
        )?;
        for (answer, count) in GATE_ANSWERS.iter().zip(&self.answers) {
            ConstCounter::new(count.load(Ordering::Relaxed))
                .encode(answers.encode_family(&[("answer", *answer)])?)?;
        }
        self.waits.encode(encoder.encode_descriptor(
            "jaypay_payout_gate_wait_seconds",
            "Time a new payout entry waited on this instance for the control row of the payouts, given or not",
            None,
            MetricType::Histogram,
        )?)
    }
}

pub async fn gate_until_the_commit(
    connection: &mut PgConnection,
    merchant_id: &str,
) -> Result<PayoutGate, sqlx::Error> {
    let asked = Instant::now();
    let held = held(connection, Lock::Shared, WAIT_OF_A_PAYOUT).await?;
    let waited = asked.elapsed();
    let gate = match held {
        Held::Row(_) => gate_read(connection, merchant_id).await?,
        Held::NoRow | Held::NotGiven => PayoutGate::NotRead,
    };
    GATES.answered(gate, waited);
    Ok(gate)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DispatchEvidence {
    Matches,
    StaleControl,
    Blocked,
    Unproven,
}

pub(super) async fn lock_obligation(
    connection: &mut PgConnection,
    entry_key: &str,
) -> Result<(), sqlx::Error> {
    wait_at_most(connection, WAIT_OF_A_PAYOUT).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-obligation'), hashtext($1))")
        .bind(entry_key)
        .execute(&mut *connection)
        .await?;
    sqlx::query("SET LOCAL lock_timeout TO DEFAULT")
        .execute(&mut *connection)
        .await?;
    Ok(())
}

pub async fn inspect_dispatch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    seen: Control,
    binding: &crate::domain::PayoutObligation,
) -> Result<DispatchEvidence, sqlx::Error> {
    let isolation: String = sqlx::query_scalar("SHOW transaction_isolation")
        .fetch_one(&mut **tx)
        .await?;
    if isolation != "read committed" {
        return Ok(DispatchEvidence::Unproven);
    }
    let Some(control) = lock_row(tx, Lock::Shared, WAIT_OF_A_PAYOUT).await? else {
        return Ok(DispatchEvidence::Unproven);
    };
    if seen != control {
        return Ok(DispatchEvidence::StaleControl);
    }
    let Ok(payment_id) = binding.payment_id.parse::<i64>() else {
        return Ok(DispatchEvidence::Unproven);
    };
    if payment_id.to_string() != binding.payment_id {
        return Ok(DispatchEvidence::Unproven);
    }
    lock_obligation(tx, &binding.entry_key).await?;
    let merchant: Option<String> = sqlx::query_scalar(
        "SELECT merchant_id::text FROM payout_obligation \
         WHERE payment_id = $1 AND debit_request_id = $2 AND entry_key = $3 \
           AND owed = $4 AND offset_kept = $5 AND sent > 0 AND sent = owed - offset_kept \
           AND currency = 'KRW' AND provenance = 'LIVE' AND control_incarnation = $6 \
           AND control_revision BETWEEN 1 AND $7 \
           AND ($8::bigint IS NULL OR control_revision = $8) \
           AND NOT EXISTS (SELECT 1 FROM ledger_entry \
                           WHERE entry_key = 'confirmed:' || payout_obligation.entry_key)",
    )
    .bind(payment_id)
    .bind(&binding.debit_request_id)
    .bind(&binding.entry_key)
    .bind(binding.owed)
    .bind(binding.offset)
    .bind(control.incarnation)
    .bind(control.revision)
    .bind(binding.control_revision)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(merchant) = merchant.filter(|id| id == &binding.merchant_id) else {
        return Ok(DispatchEvidence::Unproven);
    };
    Ok(match gate_read(tx, &merchant).await? {
        PayoutGate::Open => DispatchEvidence::Matches,
        PayoutGate::Blocked(_) | PayoutGate::NotEnforced => DispatchEvidence::Blocked,
        PayoutGate::NotRead => DispatchEvidence::Unproven,
    })
}

async fn gate_read(
    connection: &mut PgConnection,
    merchant_id: &str,
) -> Result<PayoutGate, sqlx::Error> {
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

#[derive(Clone, Debug, PartialEq)]
pub struct ControlCounted {
    pub enforced: bool,
    pub evidence_age_seconds: Option<f64>,
    pub runs_past_their_deadline: i64,
    pub blocks: Vec<(String, i64, f64)>,
}

pub async fn counted(pool: &PgPool) -> Result<Option<ControlCounted>, sqlx::Error> {
    let control: Option<(bool, Option<f64>, i64)> = sqlx::query_as(
        "SELECT control.enforced_since IS NOT NULL, \
           (SELECT extract(epoch FROM clock_timestamp() - max(read_at))::float8 \
              FROM ledger_reconciliation_run \
              WHERE outcome = 'COMPLETED' AND observed_incarnation = control.incarnation \
                AND algorithm_version = control.algorithm_version), \
           (SELECT count(*) FROM ledger_reconciliation_run \
              WHERE outcome = 'RUNNING' AND reason = 'SCHEDULED' AND deadline_at < clock_timestamp()) \
         FROM payout_control control",
    )
    .fetch_optional(pool)
    .await?;
    let Some((enforced, evidence_age_seconds, runs_past_their_deadline)) = control else {
        return Ok(None);
    };
    let blocks = sqlx::query_as(
        "SELECT cause, count(*), extract(epoch FROM clock_timestamp() - min(opened_at))::float8 \
         FROM payout_block WHERE closed_at IS NULL GROUP BY cause ORDER BY cause",
    )
    .fetch_all(pool)
    .await?;
    Ok(Some(ControlCounted {
        enforced,
        evidence_age_seconds,
        runs_past_their_deadline,
        blocks,
    }))
}

pub fn lift_outcome(outcome: &str) -> &'static str {
    [
        LIFTED,
        MISMATCH_FOUND,
        NOT_PROOF,
        ALGORITHM_NOT_SUPPORTED,
        STALE_EVIDENCE,
        BLOCK_NOT_OPEN,
        NOT_READ,
        REQUESTED,
    ]
    .into_iter()
    .find(|known| *known == outcome)
    .unwrap_or("OTHER")
}

const GATE: &str = "\
SELECT control.enforced_since IS NOT NULL, \
  control.deciding_run_id IS NOT NULL OR EXISTS (SELECT 1 FROM payout_block \
    WHERE closed_at IS NULL AND (scope = 'GLOBAL' OR merchant_id = $1)), \
  EXISTS (SELECT 1 FROM ledger_reconciliation_run \
    WHERE outcome = 'RUNNING' AND reason = 'SCHEDULED' AND deadline_at < clock_timestamp()), \
  COALESCE((SELECT max(read_at) FROM ledger_reconciliation_run \
    WHERE outcome = 'COMPLETED' AND observed_incarnation = control.incarnation \
      AND algorithm_version = control.algorithm_version) \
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
    pub run_id: Option<i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Commanded {
    Answered(Receipt),
    OtherContent,
    NotCommitted,
    NoControl,
    Enforced,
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

pub struct LedgerLift<'a> {
    pub key: &'a str,
    pub block_id: i64,
    pub by: &'a StaffReason,
}

impl LedgerLift<'_> {
    fn fingerprint(&self) -> String {
        json!({ "operation": LEDGER_LIFT, "blockId": self.block_id, "by": by(self.by) }).to_string()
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
           command.incarnation, command.revision, block.scope, block.merchant_id, block.cause, \
           command.run_id \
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
    source: Option<&'a serde_json::Value>,
}

async fn keep(connection: &mut PgConnection, kept: Kept<'_>) -> Result<Commanded, sqlx::Error> {
    sqlx::query(
        "INSERT INTO payout_control_command \
         (command_key, operation, fingerprint, staff, reason_code, reason, reference, block_id, \
          outcome, incarnation, revision, source, answered_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now())",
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
    .bind(kept.source)
    .execute(&mut *connection)
    .await?;
    if let (Some(block_id), OPENED | OBSERVED | LIFTED) = (kept.block_id, kept.outcome) {
        event_of_a_command(connection, block_id, kept.outcome, kept.at, kept.key).await?;
    }
    Ok(match receipt_of(connection, kept.key).await? {
        Some(receipt) => Commanded::Answered(receipt),
        None => Commanded::NotCommitted,
    })
}

async fn event_of_a_command(
    connection: &mut PgConnection,
    block_id: i64,
    kind: &str,
    at: Control,
    key: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO payout_block_event \
         (block_id, kind, incarnation, revision, command_key, occurred_at) \
         VALUES ($1, $2, $3, $4, $5, now())",
    )
    .bind(block_id)
    .bind(kind)
    .bind(at.incarnation)
    .bind(at.revision)
    .bind(key)
    .execute(&mut *connection)
    .await?;
    Ok(())
}

pub async fn stop(
    connection: &mut PgConnection,
    stop: &Stop<'_>,
) -> Result<Commanded, sqlx::Error> {
    let fingerprint = stop.fingerprint();
    if let Err(answer) = commanded_alone(connection, stop.key, &fingerprint).await? {
        return Ok(answer);
    }
    let (block_id, outcome, at) = opened_or_observed(connection, STAFF, stop.merchant_id).await?;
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
            source: None,
        },
    )
    .await
}

async fn opened_or_observed(
    connection: &mut PgConnection,
    cause: &'static str,
    merchant_id: Option<&str>,
) -> Result<(i64, &'static str, Control), sqlx::Error> {
    let open: Option<i64> = sqlx::query_scalar(
        "SELECT block_id FROM payout_block \
         WHERE closed_at IS NULL AND cause = $2 AND merchant_id IS NOT DISTINCT FROM $1",
    )
    .bind(merchant_id)
    .bind(cause)
    .fetch_optional(&mut *connection)
    .await?;
    let at = raised(connection).await?;
    Ok(match open {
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
            (block_id, OBSERVED, at)
        }
        None => {
            let block_id = sqlx::query_scalar(
                "INSERT INTO payout_block (scope, merchant_id, cause, opened_incarnation, opened_at, \
                   opened_revision, last_observed_incarnation, last_observed_revision) \
                 VALUES (CASE WHEN $1::text IS NULL THEN 'GLOBAL' ELSE 'MERCHANT' END, $1, $4, \
                   $2, now(), $3, $2, $3) \
                 RETURNING block_id",
            )
            .bind(merchant_id)
            .bind(at.incarnation)
            .bind(at.revision)
            .bind(cause)
            .fetch_one(&mut *connection)
            .await?;
            (block_id, OPENED, at)
        }
    })
}

pub struct Import<'a> {
    pub key: &'a str,
    pub cause: ImportedCause,
    pub merchant_id: Option<&'a str>,
    pub by: &'a StaffReason,
    pub source: &'a serde_json::Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportedCause {
    Staff,
    Ledger,
}

impl ImportedCause {
    pub fn named(name: &str) -> Option<Self> {
        match name {
            STAFF => Some(Self::Staff),
            LEDGER => Some(Self::Ledger),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Staff => STAFF,
            Self::Ledger => LEDGER,
        }
    }
}

impl Import<'_> {
    fn fingerprint(&self) -> String {
        json!({
            "operation": IMPORT,
            "cause": self.cause.name(),
            "merchantId": self.merchant_id,
            "source": self.source,
        })
        .to_string()
    }
}

pub async fn import(
    connection: &mut PgConnection,
    import: &Import<'_>,
) -> Result<Commanded, sqlx::Error> {
    let fingerprint = import.fingerprint();
    let lost = match commanded_alone(connection, import.key, &fingerprint).await? {
        Ok(_) => None,
        Err(Commanded::Answered(receipt)) => {
            if !block_closed(connection, receipt.block_id).await? {
                return Ok(Commanded::Answered(receipt));
            }
            match held(connection, Lock::Exclusive, WAIT_OF_A_COMMAND).await? {
                Held::Row(_) => {}
                Held::NoRow => return Ok(Commanded::NoControl),
                Held::NotGiven => return Ok(Commanded::NotCommitted),
            }
            let Some(receipt) = receipt_of(connection, import.key).await? else {
                return Ok(Commanded::NotCommitted);
            };
            if !block_closed(connection, receipt.block_id).await? {
                return Ok(Commanded::Answered(receipt));
            }
            Some(receipt)
        }
        Err(answer) => return Ok(answer),
    };
    let enforced: bool =
        sqlx::query_scalar("SELECT enforced_since IS NOT NULL FROM payout_control")
            .fetch_one(&mut *connection)
            .await?;
    match (enforced, lost) {
        (true, Some(receipt)) => return Ok(Commanded::Answered(receipt)),
        (true, None) => return Ok(Commanded::Enforced),
        (false, Some(_)) => {
            let (block_id, outcome, at) =
                opened_or_observed(connection, import.cause.name(), import.merchant_id).await?;
            sqlx::query(
                "UPDATE payout_control_command \
                 SET block_id = $2, outcome = $3, incarnation = $4, revision = $5, answered_at = now() \
                 WHERE command_key = $1",
            )
            .bind(import.key)
            .bind(block_id)
            .bind(outcome)
            .bind(at.incarnation)
            .bind(at.revision)
            .execute(&mut *connection)
            .await?;
            event_of_a_command(connection, block_id, outcome, at, import.key).await?;
            return Ok(match receipt_of(connection, import.key).await? {
                Some(receipt) => Commanded::Answered(receipt),
                None => Commanded::NotCommitted,
            });
        }
        (false, None) => {}
    }
    let (block_id, outcome, at) =
        opened_or_observed(connection, import.cause.name(), import.merchant_id).await?;
    keep(
        connection,
        Kept {
            key: import.key,
            operation: IMPORT,
            fingerprint: &fingerprint,
            by: import.by,
            block_id: Some(block_id),
            outcome,
            at,
            source: Some(import.source),
        },
    )
    .await
}

async fn block_closed(
    connection: &mut PgConnection,
    block_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM payout_block WHERE block_id = $1 AND closed_at IS NOT NULL)",
    )
    .bind(block_id)
    .fetch_one(&mut *connection)
    .await
}

pub async fn receipt(
    connection: &mut PgConnection,
    key: &str,
) -> Result<Option<Receipt>, sqlx::Error> {
    receipt_of(connection, key).await
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Covered {
    pub key: String,
    pub block_id: i64,
    pub scope: String,
    pub merchant_id: Option<String>,
    pub cause: String,
}

pub struct Activate<'a> {
    pub key: &'a str,
    pub cutover_id: Uuid,
    pub source_digest: &'a str,
    pub environment: &'a str,
    pub run_id: i64,
    pub evidence_max_age_seconds: i32,
    pub empty_ledger_accepted: bool,
    pub by: &'a StaffReason,
    pub covered: &'a [Covered],
    pub preflight: &'a serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Activation {
    pub activation_key: String,
    pub cutover_id: Uuid,
    pub source_digest: String,
    pub environment: String,
    pub incarnation: Uuid,
    pub activation_revision: i64,
    pub run_id: i64,
    pub evidence_max_age_seconds: i32,
    pub activated_at: OffsetDateTime,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Activated {
    Enforced(Activation),
    OtherActivation,
    NotCurrent(NotCurrent),
    NotCovered(String),
    NotInForce,
    NotCommitted,
    NoControl,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotCurrent {
    NoSuchRun,
    NotOfThisHandover,
    NotCompleted,
    OtherIncarnation,
    AlgorithmNotSupported,
    ChangedWhileRead,
    ChangedSincePublished,
    Old,
    MismatchWithoutItsBlock,
    EmptyLedgerNotAccepted,
}

impl NotCurrent {
    pub fn name(self) -> &'static str {
        match self {
            Self::NoSuchRun => "NO_SUCH_RUN",
            Self::NotOfThisHandover => "NOT_OF_THIS_HANDOVER",
            Self::NotCompleted => "NOT_COMPLETED",
            Self::OtherIncarnation => "OTHER_INCARNATION",
            Self::AlgorithmNotSupported => "ALGORITHM_NOT_SUPPORTED",
            Self::ChangedWhileRead => "CHANGED_WHILE_READ",
            Self::ChangedSincePublished => "CHANGED_SINCE_PUBLISHED",
            Self::Old => "OLD",
            Self::MismatchWithoutItsBlock => "MISMATCH_WITHOUT_ITS_BLOCK",
            Self::EmptyLedgerNotAccepted => "EMPTY_LEDGER_NOT_ACCEPTED",
        }
    }
}

const ACTIVATION: &str = "\
SELECT activation_key, cutover_id, source_digest, environment, incarnation, activation_revision, \
  run_id, evidence_max_age_seconds, activated_at \
FROM payout_control_activation";

pub async fn activation(connection: &mut PgConnection) -> Result<Option<Activation>, sqlx::Error> {
    sqlx::query_as(ACTIVATION)
        .fetch_optional(&mut *connection)
        .await
}

async fn answered_by(
    connection: &mut PgConnection,
    kept: Activation,
    asked: &Activate<'_>,
) -> Result<Activated, sqlx::Error> {
    if kept.cutover_id != asked.cutover_id
        || kept.source_digest != asked.source_digest
        || kept.environment != asked.environment
    {
        return Ok(Activated::OtherActivation);
    }
    let in_force: Option<bool> = sqlx::query_scalar(
        "SELECT enforced_since IS NOT NULL AND incarnation = $1 FROM payout_control",
    )
    .bind(kept.incarnation)
    .fetch_optional(&mut *connection)
    .await?;
    Ok(match in_force {
        Some(true) => Activated::Enforced(kept),
        Some(false) => Activated::NotInForce,
        None => Activated::NoControl,
    })
}

#[derive(FromRow)]
struct ProofRun {
    outcome: String,
    result: Option<String>,
    cutover_id: Option<Uuid>,
    source_digest: Option<String>,
    algorithm_version: i32,
    of_a_lift: bool,
    observed_incarnation: Option<Uuid>,
    observed_revision: Option<i64>,
    revision_before_publication: Option<i64>,
    published_revision: Option<i64>,
    fresh: Option<bool>,
    found_in_an_open_block: bool,
}

async fn proof_refused(
    connection: &mut PgConnection,
    control: Control,
    asked: &Activate<'_>,
) -> Result<Option<NotCurrent>, sqlx::Error> {
    let run: Option<ProofRun> = sqlx::query_as(
        "SELECT run.outcome, run.result, run.cutover_id, run.source_digest, run.algorithm_version, \
           EXISTS (SELECT 1 FROM payout_control_command command WHERE command.run_id = run.run_id) AS of_a_lift, \
           run.observed_incarnation, run.observed_revision, run.revision_before_publication, \
           run.published_revision, \
           run.read_at <= clock_timestamp() \
             AND run.read_at > clock_timestamp() - make_interval(secs => $2) AS fresh, \
           EXISTS (SELECT 1 FROM payout_block_event seen \
             JOIN payout_block block ON block.block_id = seen.block_id \
             WHERE seen.run_id = run.run_id AND block.closed_at IS NULL \
               AND block.cause = 'LEDGER' AND block.scope = 'GLOBAL') AS found_in_an_open_block \
         FROM ledger_reconciliation_run run WHERE run.run_id = $1",
    )
    .bind(asked.run_id)
    .bind(f64::from(asked.evidence_max_age_seconds))
    .fetch_optional(&mut *connection)
    .await?;
    let Some(run) = run else {
        return Ok(Some(NotCurrent::NoSuchRun));
    };
    let supported: bool = sqlx::query_scalar("SELECT algorithm_version = $1 FROM payout_control")
        .bind(RECONCILIATION_ALGORITHM)
        .fetch_one(&mut *connection)
        .await?;
    let refused = if run.cutover_id != Some(asked.cutover_id)
        || run.source_digest.as_deref() != Some(asked.source_digest)
        || run.of_a_lift
    {
        Some(NotCurrent::NotOfThisHandover)
    } else if run.outcome != "COMPLETED" {
        Some(NotCurrent::NotCompleted)
    } else if run.observed_incarnation != Some(control.incarnation) {
        Some(NotCurrent::OtherIncarnation)
    } else if !supported || run.algorithm_version != RECONCILIATION_ALGORITHM {
        Some(NotCurrent::AlgorithmNotSupported)
    } else if run.observed_revision.is_none()
        || run.observed_revision != run.revision_before_publication
    {
        Some(NotCurrent::ChangedWhileRead)
    } else if run.published_revision != Some(control.revision) {
        Some(NotCurrent::ChangedSincePublished)
    } else if run.fresh != Some(true) {
        Some(NotCurrent::Old)
    } else {
        match run.result.as_deref() {
            Some("PASS") => None,
            Some("MISMATCH") if run.found_in_an_open_block => None,
            Some("MISMATCH") => Some(NotCurrent::MismatchWithoutItsBlock),
            Some("NOT_APPLICABLE") if asked.empty_ledger_accepted => None,
            Some("NOT_APPLICABLE") => Some(NotCurrent::EmptyLedgerNotAccepted),
            _ => Some(NotCurrent::NotCompleted),
        }
    };
    Ok(refused)
}

async fn not_covered(
    connection: &mut PgConnection,
    covered: &[Covered],
) -> Result<Option<String>, sqlx::Error> {
    let keys: Vec<&str> = covered.iter().map(|item| item.key.as_str()).collect();
    let blocks: Vec<i64> = covered.iter().map(|item| item.block_id).collect();
    let scopes: Vec<&str> = covered.iter().map(|item| item.scope.as_str()).collect();
    let merchants: Vec<Option<&str>> = covered
        .iter()
        .map(|item| item.merchant_id.as_deref())
        .collect();
    let causes: Vec<&str> = covered.iter().map(|item| item.cause.as_str()).collect();
    sqlx::query_scalar(
        "SELECT missing.command_key FROM ( \
           SELECT item.command_key \
           FROM unnest($1::text[], $2::bigint[], $3::text[], $4::text[], $5::text[]) \
             AS item(command_key, block_id, scope, merchant_id, cause) \
           WHERE NOT EXISTS (SELECT 1 FROM payout_control_command command \
             JOIN payout_block block ON block.block_id = command.block_id \
             WHERE command.command_key = item.command_key AND command.operation = 'IMPORT' \
               AND block.block_id = item.block_id AND block.scope = item.scope \
               AND block.merchant_id IS NOT DISTINCT FROM item.merchant_id \
               AND block.cause = item.cause AND block.closed_at IS NULL) \
           UNION ALL \
           SELECT command.command_key FROM payout_control_command command \
           WHERE command.operation = 'IMPORT' AND command.command_key <> ALL($1::text[]) \
         ) missing ORDER BY missing.command_key LIMIT 1",
    )
    .bind(keys)
    .bind(blocks)
    .bind(scopes)
    .bind(merchants)
    .bind(causes)
    .fetch_optional(&mut *connection)
    .await
}

pub async fn activate(
    connection: &mut PgConnection,
    asked: &Activate<'_>,
) -> Result<Activated, sqlx::Error> {
    if let Some(kept) = activation(connection).await? {
        return answered_by(connection, kept, asked).await;
    }
    let control = match held(connection, Lock::Exclusive, WAIT_OF_A_COMMAND).await? {
        Held::Row(control) => control,
        Held::NoRow => return Ok(Activated::NoControl),
        Held::NotGiven => return Ok(Activated::NotCommitted),
    };
    if let Some(kept) = activation(connection).await? {
        return answered_by(connection, kept, asked).await;
    }
    let enforced: bool =
        sqlx::query_scalar("SELECT enforced_since IS NOT NULL FROM payout_control")
            .fetch_one(&mut *connection)
            .await?;
    if enforced {
        return Ok(Activated::OtherActivation);
    }
    if let Some(refused) = proof_refused(connection, control, asked).await? {
        return Ok(Activated::NotCurrent(refused));
    }
    if let Some(key) = not_covered(connection, asked.covered).await? {
        return Ok(Activated::NotCovered(key));
    }
    let at: Control = sqlx::query_as(
        "UPDATE payout_control SET revision = revision + 1, changed_at = now(), \
           enforced_since = now(), evidence_max_age_seconds = $1 \
         RETURNING incarnation, revision",
    )
    .bind(asked.evidence_max_age_seconds)
    .fetch_one(&mut *connection)
    .await?;
    let covered: Vec<serde_json::Value> = asked
        .covered
        .iter()
        .map(|item| {
            json!({
                "commandKey": item.key,
                "blockId": item.block_id,
                "scope": item.scope,
                "merchantId": item.merchant_id,
                "cause": item.cause,
            })
        })
        .collect();
    sqlx::query(
        "INSERT INTO payout_control_activation \
         (activation_key, cutover_id, source_digest, environment, incarnation, activation_revision, \
          run_id, evidence_max_age_seconds, staff, reason_code, reason, reference, covered, preflight, \
          activated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, now())",
    )
    .bind(asked.key)
    .bind(asked.cutover_id)
    .bind(asked.source_digest)
    .bind(asked.environment)
    .bind(at.incarnation)
    .bind(at.revision)
    .bind(asked.run_id)
    .bind(asked.evidence_max_age_seconds)
    .bind(&asked.by.staff)
    .bind(asked.by.code)
    .bind(&asked.by.note)
    .bind(&asked.by.reference)
    .bind(serde_json::Value::Array(covered))
    .bind(asked.preflight)
    .execute(&mut *connection)
    .await?;
    Ok(match activation(connection).await? {
        Some(kept) => Activated::Enforced(kept),
        None => Activated::NotCommitted,
    })
}

async fn block_to_lift(
    connection: &mut PgConnection,
    block_id: i64,
) -> Result<Option<(String, bool, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT block.cause, block.closed_at IS NULL, \
           (SELECT enforced_since IS NULL FROM payout_control) \
             AND EXISTS (SELECT 1 FROM payout_control_command imported \
               WHERE imported.block_id = block.block_id AND imported.operation = 'IMPORT') \
         FROM payout_block block WHERE block.block_id = $1",
    )
    .bind(block_id)
    .fetch_optional(&mut *connection)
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
    let block = block_to_lift(connection, lift.block_id).await?;
    let refused = match block {
        None => Some((None, BLOCK_NOT_FOUND)),
        Some((cause, _, _)) if cause != STAFF => Some((Some(lift.block_id), BLOCK_NOT_OF_STAFF)),
        Some((_, false, _)) => Some((Some(lift.block_id), BLOCK_NOT_OPEN)),
        Some((_, _, true)) => Some((Some(lift.block_id), HELD_FOR_THE_HANDOVER)),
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
            source: None,
        },
    )
    .await
}

#[derive(Debug, PartialEq, Eq)]
pub enum LiftAsked {
    ToRead,
    Answered(Commanded),
}

pub async fn ledger_lift_asked(
    connection: &mut PgConnection,
    lift: &LedgerLift<'_>,
) -> Result<LiftAsked, sqlx::Error> {
    let fingerprint = lift.fingerprint();
    let control = match commanded_alone(connection, lift.key, &fingerprint).await? {
        Ok(control) => control,
        Err(Commanded::Answered(receipt)) if receipt.outcome == REQUESTED => {
            let answer = ledger_lift_given_up(connection, lift.key, LIFT_GIVEN_UP_AFTER).await?;
            return Ok(LiftAsked::Answered(answer));
        }
        Err(answer) => return Ok(LiftAsked::Answered(answer)),
    };
    let block = block_to_lift(connection, lift.block_id).await?;
    let (block_id, outcome) = match block {
        None => (None, BLOCK_NOT_FOUND),
        Some((cause, _, _)) if cause != LEDGER => (Some(lift.block_id), BLOCK_NOT_OF_LEDGER),
        Some((_, false, _)) => (Some(lift.block_id), BLOCK_NOT_OPEN),
        Some((_, _, true)) => (Some(lift.block_id), HELD_FOR_THE_HANDOVER),
        Some(_) => (Some(lift.block_id), REQUESTED),
    };
    let kept = keep(
        connection,
        Kept {
            key: lift.key,
            operation: LEDGER_LIFT,
            fingerprint: &fingerprint,
            by: lift.by,
            block_id,
            outcome,
            at: control,
            source: None,
        },
    )
    .await?;
    Ok(match kept {
        Commanded::Answered(_) if outcome == REQUESTED => LiftAsked::ToRead,
        answer => LiftAsked::Answered(answer),
    })
}

async fn ledger_lift_given_up(
    connection: &mut PgConnection,
    key: &str,
    after: Duration,
) -> Result<Commanded, sqlx::Error> {
    let Some(receipt) = receipt_of(connection, key).await? else {
        return Ok(Commanded::NotCommitted);
    };
    let due: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM payout_control_command \
         WHERE command_key = $1 AND outcome = $2 \
           AND answered_at <= clock_timestamp() - make_interval(secs => $3))",
    )
    .bind(key)
    .bind(REQUESTED)
    .bind(after.as_secs_f64())
    .fetch_one(&mut *connection)
    .await?;
    if !due {
        return Ok(Commanded::Answered(receipt));
    }
    match held(connection, Lock::Exclusive, WAIT_OF_A_COMMAND).await? {
        Held::Row(_) => {}
        Held::NoRow => return Ok(Commanded::NoControl),
        Held::NotGiven => return Ok(Commanded::Answered(receipt)),
    }
    sqlx::query(
        "UPDATE payout_control_command SET outcome = $2, answered_at = now() \
         WHERE command_key = $1 AND outcome = $3",
    )
    .bind(key)
    .bind(NOT_READ)
    .bind(REQUESTED)
    .execute(&mut *connection)
    .await?;
    Ok(match receipt_of(connection, key).await? {
        Some(receipt) => Commanded::Answered(receipt),
        None => Commanded::NotCommitted,
    })
}

pub async fn ledger_lift_ended(
    connection: &mut PgConnection,
    key: &str,
) -> Result<Commanded, sqlx::Error> {
    ledger_lift_given_up(connection, key, Duration::ZERO).await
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
    pub imported: Option<serde_json::Value>,
}

#[derive(Clone, Copy, Debug, FromRow)]
pub struct ControlRead {
    pub incarnation: Uuid,
    pub revision: i64,
    pub algorithm_version: i32,
    pub enforced_since: Option<OffsetDateTime>,
    pub evidence_max_age_seconds: Option<i32>,
    pub evidence_read_at: Option<OffsetDateTime>,
    pub runs_past_their_deadline: i64,
}

pub struct WholeControl {
    pub control: ControlRead,
    pub blocks: Vec<OpenBlock>,
    pub activation: Option<Activation>,
}

pub async fn read(connection: &mut PgConnection) -> Result<Option<WholeControl>, sqlx::Error> {
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *connection)
        .await?;
    let Some(control) = sqlx::query_as::<_, ControlRead>(
        "SELECT control.incarnation, control.revision, control.algorithm_version, control.enforced_since, \
           control.evidence_max_age_seconds, \
           (SELECT max(read_at) FROM ledger_reconciliation_run \
              WHERE outcome = 'COMPLETED' AND observed_incarnation = control.incarnation \
                AND algorithm_version = control.algorithm_version) AS evidence_read_at, \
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
           command.staff, command.reason_code, command.reason, command.reference, \
           (SELECT jsonb_agg(jsonb_build_object('commandKey', imported.command_key, 'source', imported.source) \
              ORDER BY imported.command_key) \
            FROM payout_control_command imported \
            WHERE imported.block_id = block.block_id AND imported.operation = 'IMPORT') AS imported \
         FROM payout_block block \
         LEFT JOIN payout_block_event opened \
           ON opened.block_id = block.block_id AND opened.kind = 'OPENED' \
         LEFT JOIN payout_control_command command ON command.command_key = opened.command_key \
         WHERE block.closed_at IS NULL \
         ORDER BY block.block_id",
    )
    .fetch_all(&mut *connection)
    .await?;
    let activation = activation(connection).await?;
    Ok(Some(WholeControl {
        control,
        blocks,
        activation,
    }))
}

pub enum Changing {
    Held(Control),
    NoRow,
    NotHeld,
}

impl Changing {
    pub fn fenced(self) -> Option<Option<Control>> {
        match self {
            Self::Held(control) => Some(Some(control)),
            Self::NoRow => Some(None),
            Self::NotHeld => None,
        }
    }
}

pub async fn changing(
    connection: &mut PgConnection,
    wait: Duration,
) -> Result<Changing, sqlx::Error> {
    Ok(match held(connection, Lock::Exclusive, wait).await? {
        Held::Row(control) => Changing::Held(control),
        Held::NoRow => Changing::NoRow,
        Held::NotGiven => Changing::NotHeld,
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
    completed: Completed<'_>,
) -> Result<(), sqlx::Error> {
    let Completed {
        run_id,
        result,
        clean,
        seen,
        lift,
    } = completed;
    let found = result == ControlResult::Mismatch;
    let supported: bool = sqlx::query_scalar("SELECT algorithm_version = $1 FROM payout_control")
        .bind(RECONCILIATION_ALGORITHM)
        .fetch_one(&mut *connection)
        .await?;
    let gap = match (lift, seen) {
        (None, Some(seen)) if supported && result != ControlResult::Incomplete => {
            gap_seen_by(connection, control, seen).await?
        }
        _ => None,
    };
    let decided = match lift {
        Some(lift) if still_asked(connection, &lift.key).await? => {
            let proof = Proof {
                result,
                clean,
                seen,
                supported,
            };
            Some((lift, lift_decided(connection, control, lift, proof).await?))
        }
        _ => None,
    };
    let lifts = matches!(decided, Some((_, LIFTED)));
    let before = control.revision;
    let control = if found || gap.is_some() || lifts {
        raised(connection).await?
    } else {
        control
    };
    sqlx::query(
        "UPDATE ledger_reconciliation_run SET revision_before_publication = $2, published_revision = $3 \
         WHERE run_id = $1",
    )
    .bind(run_id)
    .bind(before)
    .bind(control.revision)
    .execute(&mut *connection)
    .await?;
    if found {
        observed_by_a_run(connection, control, LEDGER, run_id).await?;
    }
    if let Some(block_id) = gap {
        closed(connection, block_id, control).await?;
        event_of_a_run(connection, block_id, CLOSED, control, run_id).await?;
    }
    if let Some((lift, outcome)) = decided {
        if lifts {
            closed(connection, lift.block_id, control).await?;
            event_of_a_command(connection, lift.block_id, LIFTED, control, &lift.key).await?;
        }
        sqlx::query(
            "UPDATE payout_control_command \
             SET outcome = $2, run_id = $3, incarnation = $4, revision = $5, answered_at = now() \
             WHERE command_key = $1 AND outcome = $6",
        )
        .bind(&lift.key)
        .bind(outcome)
        .bind(run_id)
        .bind(control.incarnation)
        .bind(control.revision)
        .bind(REQUESTED)
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}

pub struct Completed<'a> {
    pub run_id: i64,
    pub result: ControlResult,
    pub clean: bool,
    pub seen: Option<ControlSeen>,
    pub lift: Option<&'a LiftOf>,
}

struct Proof {
    result: ControlResult,
    clean: bool,
    seen: Option<ControlSeen>,
    supported: bool,
}

async fn still_asked(connection: &mut PgConnection, key: &str) -> Result<bool, sqlx::Error> {
    let outcome: Option<String> =
        sqlx::query_scalar("SELECT outcome FROM payout_control_command WHERE command_key = $1")
            .bind(key)
            .fetch_optional(&mut *connection)
            .await?;
    Ok(outcome.as_deref() == Some(REQUESTED))
}

async fn lift_decided(
    connection: &mut PgConnection,
    control: Control,
    lift: &LiftOf,
    proof: Proof,
) -> Result<&'static str, sqlx::Error> {
    let current = ControlSeen {
        incarnation: control.incarnation,
        revision: control.revision,
    };
    Ok(match proof.result {
        ControlResult::Mismatch => MISMATCH_FOUND,
        ControlResult::Incomplete | ControlResult::NotApplicable => NOT_PROOF,
        ControlResult::Pass if !proof.clean => NOT_PROOF,
        ControlResult::Pass if !proof.supported => ALGORITHM_NOT_SUPPORTED,
        ControlResult::Pass if proof.seen != Some(current) => STALE_EVIDENCE,
        ControlResult::Pass => {
            let open: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM payout_block \
                 WHERE block_id = $1 AND cause = $2 AND closed_at IS NULL)",
            )
            .bind(lift.block_id)
            .bind(LEDGER)
            .fetch_one(&mut *connection)
            .await?;
            let held = matches!(
                block_to_lift(connection, lift.block_id).await?,
                Some((_, _, true))
            );
            match (open, held) {
                (false, _) => BLOCK_NOT_OPEN,
                (true, true) => HELD_FOR_THE_HANDOVER,
                (true, false) => LIFTED,
            }
        }
    })
}

async fn closed(
    connection: &mut PgConnection,
    block_id: i64,
    control: Control,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE payout_block SET closed_incarnation = $2, closed_revision = $3, closed_at = clock_timestamp() \
         WHERE block_id = $1 AND closed_at IS NULL",
    )
    .bind(block_id)
    .bind(control.incarnation)
    .bind(control.revision)
    .execute(&mut *connection)
    .await?;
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
           AND (last_observed_incarnation <> $1 OR last_observed_revision <= $2)",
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
    held_for_a_correction(connection).await?;
    advanced_by_a_correction(connection).await
}

pub async fn held_for_a_correction(connection: &mut PgConnection) -> Result<(), sqlx::Error> {
    match held(connection, Lock::Exclusive, WAIT_OF_A_COMMAND).await? {
        Held::Row(_) => Ok(()),
        Held::NoRow | Held::NotGiven => Err(sqlx::Error::Configuration(Box::new(ControlNotHeld))),
    }
}

pub async fn advanced_by_a_correction(connection: &mut PgConnection) -> Result<i64, sqlx::Error> {
    Ok(raised(connection).await?.revision)
}

#[derive(Debug)]
pub struct ControlNotHeld;

impl std::fmt::Display for ControlNotHeld {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PAYOUT_CONTROL_NOT_READ: the control of the payouts was not held for a correction of the ledger")
    }
}

impl std::error::Error for ControlNotHeld {}

pub fn not_held(failure: &sqlx::Error) -> bool {
    matches!(failure, sqlx::Error::Configuration(cause) if cause.is::<ControlNotHeld>())
}
