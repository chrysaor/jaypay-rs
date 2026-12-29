use std::iter::successors;

use jaypay_business_zone::BusinessZone;
use jaypay_common::{database::Database, metrics::Gauge};
use sqlx::{FromRow, PgExecutor, Postgres, Transaction};
use time::{Date, OffsetDateTime, PrimitiveDateTime};
use tracing::{error, warn};

use crate::{
    NAME,
    application::{ActFailed, Asked, Fetched, StatementBooks, StoreFailed},
    domain::{
        BankBalance, Difference, DifferenceAction, DifferenceChange, DifferenceKind,
        DifferenceState, Disagreement, DisagreementKind, Evidence, Finding, Held, IssuesInForce,
        LinesInForce, ListedIssue, OpenDisagreement, Ours, RunOutcome,
        STATEMENT_SERVICE_REASON_CODE, Said, SaidBy, StaffReason, Statement, StatementControls,
        StatementInForce, StatementIssue, StatementLine, StatementRevision, StatementRun,
        TransferStatus, day_text, disagreement,
    },
};

const RECONCILIATION_LOCK: &str = "bank-statement-reconciliation";
macro_rules! statement_transfers {
    () => {
        "WITH transfers AS NOT MATERIALIZED (
           SELECT request_id, requested_at, status, amount, from_bank_account_number,
                  to_bank_account_number, NULL::bigint AS transaction_number,
                  request_id LIKE 'settlement-%' OR request_id LIKE 'payout-batch-%' AS payout
           FROM bank_transfer
           UNION ALL
           SELECT a.attempt_key, a.recorded_at, 'SUCCEEDED', a.amount, $4::text,
                  NULL::text, d.transaction_number, true
           FROM payout_batch_attempt a JOIN payout_batch_delivery d USING (batch_id)
           WHERE d.kind = 'MOVEMENT' AND d.acknowledged_at IS NOT NULL
             AND NOT EXISTS (SELECT FROM bank_transfer t WHERE t.request_id = a.attempt_key)
           UNION ALL
           SELECT back.request_id, back.received_at, 'SUCCEEDED', a.amount, NULL::text,
                  $4::text, d.transaction_number, true
           FROM payout_batch_attempt a JOIN payout_batch_delivery d USING (batch_id)
           JOIN pretend_bank_received_transfer back ON back.transaction_number = d.transaction_number
           WHERE d.kind = 'RETURN' AND d.acknowledged_at IS NOT NULL
             AND NOT EXISTS (SELECT FROM bank_transfer t WHERE t.request_id = back.request_id)
         ), "
    };
}

macro_rules! asked_again {
    ($last:literal, $since:literal) => {
        concat!(
            $last,
            " < now() - least(interval '1 hour', interval '1 minute' + (",
            $last,
            " - ",
            $since,
            "))"
        )
    };
}

pub struct StatementGauges {
    pub disagreements_open: Gauge,
    pub differences_open: Gauge,
    pub days_not_reconciled: Gauge,
}

pub struct PgStatements {
    database: Database,
    zone: BusinessZone,
    gauges: StatementGauges,
}

impl PgStatements {
    pub fn new(database: Database, zone: BusinessZone, gauges: StatementGauges) -> Self {
        Self {
            database,
            zone,
            gauges,
        }
    }
}

fn failed(failure: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&failure);
    error!(error = %failure, "The store of the bank statement reconciliation failed");
    StoreFailed
}

fn unknown(column: &str, value: &str) -> StoreFailed {
    error!(
        column,
        value, "The bank statement reconciliation holds a value nobody knows"
    );
    StoreFailed
}

#[derive(FromRow)]
struct RunRow {
    run_id: i64,
    day: Date,
    outcome: String,
    attempts: i32,
    matched: i32,
    differences: i32,
    first_tried_at: OffsetDateTime,
    last_tried_at: OffsetDateTime,
    reconciled_at: Option<OffsetDateTime>,
    revision: Option<i32>,
    rechecks: i32,
    last_rechecked_at: Option<OffsetDateTime>,
}

impl TryFrom<RunRow> for StatementRun {
    type Error = StoreFailed;

    fn try_from(row: RunRow) -> Result<Self, StoreFailed> {
        Ok(Self {
            id: row.run_id,
            day: row.day,
            outcome: RunOutcome::named(&row.outcome)
                .ok_or_else(|| unknown("outcome", &row.outcome))?,
            attempts: row.attempts,
            matched: row.matched,
            differences: row.differences,
            first_tried_at: row.first_tried_at,
            last_tried_at: row.last_tried_at,
            reconciled_at: row.reconciled_at,
            revision: row.revision,
            rechecks: row.rechecks,
            last_rechecked_at: row.last_rechecked_at,
        })
    }
}

macro_rules! run_columns {
    () => {
        "run_id, day, outcome, attempts, matched, differences, first_tried_at, last_tried_at, \
         reconciled_at, revision, rechecks, last_rechecked_at"
    };
}

#[derive(FromRow)]
struct DifferenceRow {
    difference_id: i64,
    request_id: String,
    kind: String,
    state: String,
    day: Date,
    our_status: Option<String>,
    our_amount: Option<i64>,
    bank_amount: Option<i64>,
    bank_lines: i32,
    revision: i32,
    follows_difference_id: Option<i64>,
    found_at: OffsetDateTime,
    resolution: Option<String>,
    resolved_at: Option<OffsetDateTime>,
}

impl TryFrom<DifferenceRow> for Difference {
    type Error = StoreFailed;

    fn try_from(row: DifferenceRow) -> Result<Self, StoreFailed> {
        Ok(Self {
            id: row.difference_id,
            kind: DifferenceKind::named(&row.kind).ok_or_else(|| unknown("kind", &row.kind))?,
            state: DifferenceState::named(&row.state)
                .ok_or_else(|| unknown("state", &row.state))?,
            request_id: row.request_id,
            day: row.day,
            our_status: row.our_status,
            our_amount: row.our_amount,
            bank_amount: row.bank_amount,
            bank_lines: row.bank_lines,
            revision: row.revision,
            follows: row.follows_difference_id,
            found_at: row.found_at,
            resolution: row.resolution,
            resolved_at: row.resolved_at,
        })
    }
}

macro_rules! difference_columns {
    () => {
        "difference_id, request_id, kind, state, day, our_status, our_amount, bank_amount, \
         bank_lines, revision, follows_difference_id, found_at, resolution, resolved_at"
    };
}

#[derive(FromRow)]
struct ChangeRow {
    change_id: i64,
    difference_id: i64,
    action: String,
    state_before: Option<String>,
    state_after: String,
    changed_by: String,
    staff: Option<String>,
    reason_code: String,
    reason: String,
    reference: Option<String>,
    service: Option<String>,
    revision: Option<i32>,
    changed_at: OffsetDateTime,
}

impl From<ChangeRow> for DifferenceChange {
    fn from(row: ChangeRow) -> Self {
        Self {
            id: row.change_id,
            difference_id: row.difference_id,
            action: row.action,
            state_before: row.state_before,
            state_after: row.state_after,
            changed_by: row.changed_by,
            staff: row.staff,
            reason_code: row.reason_code,
            reason: row.reason,
            reference: row.reference,
            service: row.service,
            revision: row.revision,
            changed_at: row.changed_at,
        }
    }
}

#[derive(FromRow)]
struct EvidenceRow {
    request_id: String,
    status: Option<String>,
    our_amount: Option<i64>,
    bank_amounts: Vec<i64>,
    window_closed: bool,
    of_the_day: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Facts {
    kind: DifferenceKind,
    our_status: Option<String>,
    our_amount: Option<i64>,
    bank_amount: Option<i64>,
    bank_lines: i32,
}

impl Facts {
    fn of(kind: DifferenceKind, row: &EvidenceRow) -> Result<Self, sqlx::Error> {
        let bank_amount = if row.bank_amounts.is_empty() {
            None
        } else {
            let total = row
                .bank_amounts
                .iter()
                .copied()
                .map(i128::from)
                .sum::<i128>();
            Some(i64::try_from(total).map_err(|error| sqlx::Error::Encode(error.into()))?)
        };
        Ok(Self {
            kind,
            our_status: row.status.clone(),
            our_amount: row.status.as_ref().and(row.our_amount),
            bank_amount,
            bank_lines: i32::try_from(row.bank_amounts.len())
                .map_err(|error| sqlx::Error::Encode(error.into()))?,
        })
    }
}

#[derive(FromRow)]
struct Unresolved {
    difference_id: i64,
    kind: String,
    state: String,
    our_status: Option<String>,
    our_amount: Option<i64>,
    bank_amount: Option<i64>,
    bank_lines: i32,
}

impl Unresolved {
    fn holds(&self, facts: &Facts) -> bool {
        self.kind == facts.kind.name()
            && self.our_status == facts.our_status
            && self.our_amount == facts.our_amount
            && self.bank_amount == facts.bank_amount
            && self.bank_lines == facts.bank_lines
    }
}

struct SystemChange<'a> {
    action: &'a str,
    reason: String,
    revision: i32,
}

async fn note_system_change(
    transaction: &mut Transaction<'_, Postgres>,
    difference_id: i64,
    state_before: Option<&str>,
    state_after: DifferenceState,
    change: SystemChange<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO bank_statement_difference_change \
         (difference_id, action, state_before, state_after, changed_by, reason_code, reason, service, revision) \
         VALUES ($1, $2, $3, $4, 'SYSTEM', $5, $6, $7, $8)",
    )
    .bind(difference_id)
    .bind(change.action)
    .bind(state_before)
    .bind(state_after.name())
    .bind(STATEMENT_SERVICE_REASON_CODE)
    .bind(change.reason)
    .bind(NAME)
    .bind(change.revision)
    .execute(&mut **transaction)
    .await
    .map(|_| ())
}

async fn close_by_system(
    transaction: &mut Transaction<'_, Postgres>,
    unresolved: &Unresolved,
    resolution: &str,
    reason: String,
    revision: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE bank_statement_difference SET state = 'RESOLVED', resolution = $2, resolved_at = now() \
         WHERE difference_id = $1",
    )
    .bind(unresolved.difference_id)
    .bind(resolution)
    .execute(&mut **transaction)
    .await?;
    note_system_change(
        transaction,
        unresolved.difference_id,
        Some(&unresolved.state),
        DifferenceState::Resolved,
        SystemChange {
            action: resolution,
            reason,
            revision,
        },
    )
    .await
}

async fn open(
    transaction: &mut Transaction<'_, Postgres>,
    day: Date,
    reconciling: Reconciling,
    request_id: &str,
    facts: &Facts,
) -> Result<(), sqlx::Error> {
    let follows: Option<i64> = sqlx::query_scalar(
        "SELECT max(difference_id) FROM bank_statement_difference \
         WHERE request_id = $1 AND resolution = 'RESOLVED_BY_STAFF'",
    )
    .bind(request_id)
    .fetch_one(&mut **transaction)
    .await?;
    let difference_id: i64 = sqlx::query_scalar(
        "INSERT INTO bank_statement_difference \
         (request_id, kind, state, day, our_status, our_amount, bank_amount, bank_lines, revision, \
          follows_difference_id) \
         VALUES ($1, $2, 'OPEN', $3, $4, $5, $6, $7, $8, $9) RETURNING difference_id",
    )
    .bind(request_id)
    .bind(facts.kind.name())
    .bind(day)
    .bind(&facts.our_status)
    .bind(facts.our_amount)
    .bind(facts.bank_amount)
    .bind(facts.bank_lines)
    .bind(reconciling.revision)
    .bind(follows)
    .fetch_one(&mut **transaction)
    .await?;
    let reason = match follows {
        Some(resolved) => format!(
            "Revision {} of the statement of {} found {}, which is not what difference {resolved} held when a person resolved it",
            reconciling.revision,
            day_text(day),
            facts.kind.name()
        ),
        None => format!(
            "The reconciliation of {} found {}",
            day_text(day),
            facts.kind.name()
        ),
    };
    note_system_change(
        transaction,
        difference_id,
        None,
        DifferenceState::Open,
        SystemChange {
            action: "FOUND",
            reason,
            revision: reconciling.revision,
        },
    )
    .await
}

#[derive(Clone, Copy, Debug)]
struct Reconciling {
    revision: i32,
    corrected: bool,
}

#[derive(Default)]
struct Tally {
    matched: i32,
    differences: i32,
}

impl Tally {
    fn count_difference(&mut self, row: &EvidenceRow) {
        if row.of_the_day {
            self.differences += 1;
        }
    }
}

async fn note_finding(
    transaction: &mut Transaction<'_, Postgres>,
    day: Date,
    reconciling: Reconciling,
    row: &EvidenceRow,
    finding: Finding,
    tally: &mut Tally,
) -> Result<(), sqlx::Error> {
    let unresolved = sqlx::query_as::<_, Unresolved>(
        "SELECT difference_id, kind, state, our_status, our_amount, bank_amount, bank_lines \
         FROM bank_statement_difference WHERE request_id = $1 AND state <> 'RESOLVED' FOR UPDATE",
    )
    .bind(&row.request_id)
    .fetch_optional(&mut **transaction)
    .await?;
    let kind = match finding {
        Finding::NotYetDecided => return Ok(()),
        Finding::Matched => {
            if row.of_the_day && (row.status.is_some() || !row.bank_amounts.is_empty()) {
                tally.matched += 1;
            }
            if let Some(unresolved) = unresolved {
                let (resolution, reason) = if reconciling.corrected {
                    (
                        "CORRECTED_BY_THE_BANK",
                        format!(
                            "Revision {} of the statement of {} corrected it, and the transfer and the statement agree",
                            reconciling.revision,
                            day_text(day)
                        ),
                    )
                } else {
                    (
                        "MATCHED_LATER",
                        format!(
                            "The reconciliation of {} found the transfer and the statement agree",
                            day_text(day)
                        ),
                    )
                };
                close_by_system(
                    transaction,
                    &unresolved,
                    resolution,
                    reason,
                    reconciling.revision,
                )
                .await?;
            }
            return Ok(());
        }
        Finding::Differs(kind) => kind,
    };
    let facts = Facts::of(kind, row)?;
    if let Some(unresolved) = unresolved {
        if unresolved.holds(&facts) {
            tally.count_difference(row);
            return Ok(());
        }
        close_by_system(
            transaction,
            &unresolved,
            "SUPERSEDED",
            format!(
                "The reconciliation of {} with revision {} of its statement found {} instead",
                day_text(day),
                reconciling.revision,
                kind.name()
            ),
            reconciling.revision,
        )
        .await?;
    }
    let accepted: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM bank_statement_difference \
         WHERE request_id = $1 AND resolution = 'RESOLVED_BY_STAFF' AND kind = $2 \
           AND our_status IS NOT DISTINCT FROM $3 AND our_amount IS NOT DISTINCT FROM $4 \
           AND bank_amount IS NOT DISTINCT FROM $5 AND bank_lines = $6)",
    )
    .bind(&row.request_id)
    .bind(kind.name())
    .bind(&facts.our_status)
    .bind(facts.our_amount)
    .bind(facts.bank_amount)
    .bind(facts.bank_lines)
    .fetch_one(&mut **transaction)
    .await?;
    if accepted {
        return Ok(());
    }
    open(transaction, day, reconciling, &row.request_id, &facts).await?;
    tally.count_difference(row);
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keeping {
    NotCorrected { new_revision: Option<i32> },
    Corrected,
}

#[derive(FromRow)]
struct IssueRow {
    day: Date,
    sequence: i32,
    document: String,
    digest: Vec<u8>,
    closing_balance: i64,
}

impl TryFrom<IssueRow> for StatementIssue {
    type Error = StoreFailed;

    fn try_from(row: IssueRow) -> Result<Self, StoreFailed> {
        Ok(Self {
            day: row.day,
            sequence: row.sequence,
            digest: row
                .digest
                .try_into()
                .map_err(|_| unknown("digest", &row.document))?,
            document: row.document,
            closing_balance: row.closing_balance,
        })
    }
}

#[derive(FromRow)]
struct ListedRow {
    #[sqlx(flatten)]
    issue: IssueRow,
    listed_at: OffsetDateTime,
}

#[derive(FromRow)]
struct InForceRow {
    revision: i32,
    opening_balance: i64,
    closing_balance: i64,
    line_count: i32,
    document: String,
    bank_sequence: i32,
    control_credits: String,
    control_debits: String,
}

#[derive(FromRow)]
struct LineRow {
    transaction_number: i64,
    request_id: String,
    amount: i64,
    booked_at: OffsetDateTime,
}

impl From<LineRow> for StatementLine {
    fn from(row: LineRow) -> Self {
        Self {
            transaction_number: row.transaction_number,
            request_id: row.request_id,
            amount: row.amount,
            booked_at: row.booked_at,
        }
    }
}

impl PgStatements {
    async fn newest(
        connection: impl PgExecutor<'_>,
        account: &str,
        day: Date,
    ) -> Result<Option<InForceRow>, StoreFailed> {
        sqlx::query_as::<_, InForceRow>(
            "SELECT revision, opening_balance, closing_balance, line_count, document, bank_sequence, \
               control_credits::text AS control_credits, control_debits::text AS control_debits \
             FROM (SELECT * FROM bank_statement WHERE day = $2 ORDER BY revision DESC LIMIT 1) newest \
             WHERE account = $1 AND document IS NOT NULL",
        )
        .bind(account)
        .bind(day)
        .fetch_optional(connection)
        .await
        .map_err(failed)
    }

    async fn is_kept(
        transaction: &mut Transaction<'_, Postgres>,
        day: Date,
    ) -> Result<bool, StoreFailed> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM bank_statement WHERE day = $1)")
            .bind(day)
            .fetch_one(&mut **transaction)
            .await
            .map_err(failed)
    }

    async fn held(
        transaction: &mut Transaction<'_, Postgres>,
        account: &str,
        day: Date,
        said: Option<&StatementIssue>,
    ) -> Result<Held, StoreFailed> {
        let listed = sqlx::query_as::<_, IssueRow>(
            "SELECT day, sequence, document, digest, closing_balance FROM bank_statement_issue \
             WHERE account = $1 AND day = $2 ORDER BY sequence DESC LIMIT 1",
        )
        .bind(account)
        .bind(day)
        .fetch_optional(&mut **transaction)
        .await
        .map_err(failed)?;
        let kept = sqlx::query_as::<_, IssueRow>(
            "SELECT day, bank_sequence AS sequence, document, digest, closing_balance \
             FROM (SELECT * FROM bank_statement WHERE day = $2 ORDER BY revision DESC LIMIT 1) newest \
             WHERE account = $1 AND document IS NOT NULL",
        )
        .bind(account)
        .bind(day)
        .fetch_optional(&mut **transaction)
        .await
        .map_err(failed)?;
        let under_the_same_document = sqlx::query_as::<_, IssueRow>(
            "SELECT day, sequence, document, digest, closing_balance FROM bank_statement_issue \
             WHERE document = $1 \
             UNION ALL SELECT day, bank_sequence, document, digest, closing_balance FROM bank_statement kept \
             WHERE document = $1 AND NOT EXISTS (SELECT 1 FROM bank_statement_disagreement told \
               WHERE told.account = kept.account AND told.day = kept.day AND told.said_by = 'STATEMENT' \
                 AND told.kind = 'ONE_ISSUE_TWO_CONTENTS' AND told.said_digest = kept.digest)",
        )
        .bind(said.map(|said| &said.document))
        .fetch_all(&mut **transaction)
        .await
        .map_err(failed)?;
        Ok(Held {
            listed: listed.map(StatementIssue::try_from).transpose()?,
            kept: kept.map(StatementIssue::try_from).transpose()?,
            under_the_same_document: under_the_same_document
                .into_iter()
                .map(StatementIssue::try_from)
                .collect::<Result<_, _>>()?,
        })
    }

    async fn overtaken(
        transaction: &mut Transaction<'_, Postgres>,
        account: &str,
        day: Date,
        asked_at: OffsetDateTime,
    ) -> Result<bool, StoreFailed> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM bank_statement_listed_day \
                 WHERE account = $1 AND day = $2 AND heard_at >= $3) \
               OR EXISTS (SELECT 1 FROM bank_statement_disagreement \
                 WHERE account = $1 AND day = $2 AND said_by = 'STATEMENT' AND last_seen_at >= $3)",
        )
        .bind(account)
        .bind(day)
        .bind(asked_at)
        .fetch_one(&mut **transaction)
        .await
        .map_err(failed)
    }

    async fn hear(
        transaction: &mut Transaction<'_, Postgres>,
        account: &str,
        day: Date,
        said: Said<'_>,
    ) -> Result<Option<Disagreement>, StoreFailed> {
        let held = Self::held(transaction, account, day, said.issue()).await?;
        let Some(found) = disagreement(said, &held) else {
            sqlx::query(
                "UPDATE bank_statement_disagreement SET resolved_at = clock_timestamp(), resolution = 'AGREES' \
                 WHERE account = $1 AND day = $2 AND said_by = $3 AND resolved_at IS NULL",
            )
            .bind(account)
            .bind(day)
            .bind(said.by().name())
            .execute(&mut **transaction)
            .await
            .map_err(failed)?;
            return Ok(None);
        };
        let issue = said.issue();
        let repeated = sqlx::query(
            "UPDATE bank_statement_disagreement SET last_seen_at = clock_timestamp(), \
               times_seen = times_seen + 1, held_day = $9, held_document = $10, held_sequence = $11, \
               held_digest = $12, held_closing_balance = $13 \
             WHERE account = $1 AND day = $2 AND said_by = $3 AND resolved_at IS NULL AND kind = $4 \
               AND said_document IS NOT DISTINCT FROM $5 AND said_sequence IS NOT DISTINCT FROM $6 \
               AND said_digest IS NOT DISTINCT FROM $7 AND said_closing_balance IS NOT DISTINCT FROM $8",
        )
        .bind(account)
        .bind(day)
        .bind(said.by().name())
        .bind(found.kind.name())
        .bind(issue.map(|issue| &issue.document))
        .bind(issue.map(|issue| issue.sequence))
        .bind(issue.map(|issue| issue.digest.as_slice()))
        .bind(issue.map(|issue| issue.closing_balance))
        .bind(found.held.day)
        .bind(&found.held.document)
        .bind(found.held.sequence)
        .bind(found.held.digest.as_slice())
        .bind(found.held.closing_balance)
        .execute(&mut **transaction)
        .await
        .map_err(failed)?;
        if repeated.rows_affected() > 0 {
            return Ok(Some(found));
        }
        let since: Option<OffsetDateTime> = sqlx::query_scalar(
            "UPDATE bank_statement_disagreement SET resolved_at = clock_timestamp(), \
               resolution = 'SAID_OTHERWISE' \
             WHERE account = $1 AND day = $2 AND said_by = $3 AND resolved_at IS NULL \
             RETURNING disagreeing_since",
        )
        .bind(account)
        .bind(day)
        .bind(said.by().name())
        .fetch_optional(&mut **transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO bank_statement_disagreement \
             (account, day, said_by, kind, said_document, said_sequence, said_digest, said_closing_balance, \
              held_day, held_document, held_sequence, held_digest, held_closing_balance, \
              disagreeing_since, first_seen_at, last_seen_at) \
             SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, coalesce($14, at), at, at \
             FROM clock_timestamp() AS at",
        )
        .bind(account)
        .bind(day)
        .bind(said.by().name())
        .bind(found.kind.name())
        .bind(issue.map(|issue| &issue.document))
        .bind(issue.map(|issue| issue.sequence))
        .bind(issue.map(|issue| issue.digest.as_slice()))
        .bind(issue.map(|issue| issue.closing_balance))
        .bind(found.held.day)
        .bind(&found.held.document)
        .bind(found.held.sequence)
        .bind(found.held.digest.as_slice())
        .bind(found.held.closing_balance)
        .bind(since)
        .execute(&mut **transaction)
        .await
        .map_err(failed)?;
        warn!(
            %day,
            said_by = said.by().name(),
            kind = found.kind.name(),
            said = ?issue,
            held = ?found.held,
            "What the bank said about a statement disagrees with what is known of it, so it is recorded and the bank is asked again later"
        );
        Ok(Some(found))
    }

    async fn upsert_run(
        transaction: &mut Transaction<'_, Postgres>,
        day: Date,
        outcome: RunOutcome,
        tally: &Tally,
        revision: Option<i32>,
    ) -> Result<StatementRun, StoreFailed> {
        let row = sqlx::query_as::<_, RunRow>(concat!(
            "INSERT INTO bank_statement_run AS run \
             (day, outcome, attempts, matched, differences, reconciled_at, revision) \
             VALUES ($1, $2, 1, $3, $4, CASE WHEN $5 THEN now() END, $6) \
             ON CONFLICT (day) DO UPDATE SET outcome = EXCLUDED.outcome, \
               attempts = run.attempts + 1, matched = EXCLUDED.matched, \
               differences = EXCLUDED.differences, last_tried_at = now(), \
               reconciled_at = EXCLUDED.reconciled_at, revision = EXCLUDED.revision \
             RETURNING ",
            run_columns!()
        ))
        .bind(day)
        .bind(outcome.name())
        .bind(tally.matched)
        .bind(tally.differences)
        .bind(outcome.reconciled())
        .bind(revision)
        .fetch_one(&mut **transaction)
        .await
        .map_err(failed)?;
        StatementRun::try_from(row)
    }

    async fn kept_revision(
        transaction: &mut Transaction<'_, Postgres>,
        day: Date,
        revision: i32,
    ) -> Result<Option<Statement>, sqlx::Error> {
        let balances: Option<(i64, i64)> = sqlx::query_as(
            "SELECT opening_balance, closing_balance FROM bank_statement WHERE day = $1 AND revision = $2",
        )
        .bind(day)
        .bind(revision)
        .fetch_optional(&mut **transaction)
        .await?;
        let Some((opening_balance, closing_balance)) = balances else {
            return Ok(None);
        };
        let lines = sqlx::query_as::<_, LineRow>(
            "SELECT transaction_number, request_id, amount, booked_at FROM bank_statement_line \
             WHERE day = $1 AND revision = $2 ORDER BY transaction_number",
        )
        .bind(day)
        .bind(revision)
        .fetch_all(&mut **transaction)
        .await?;
        Ok(Some(Statement {
            opening_balance,
            closing_balance,
            lines: lines.into_iter().map(StatementLine::from).collect(),
        }))
    }

    async fn same_as_kept(
        transaction: &mut Transaction<'_, Postgres>,
        day: Date,
        revision: i32,
        statement: &Statement,
        competing: bool,
    ) -> Result<bool, sqlx::Error> {
        let same = Self::kept_revision(transaction, day, revision)
            .await?
            .is_some_and(|kept| kept.same_as(statement));
        if competing && !same {
            warn!(
                %day,
                revision,
                "Concurrent bank answers differ. Check the saved revision against the bank"
            );
        }
        Ok(same)
    }

    async fn keep_statement(
        transaction: &mut Transaction<'_, Postgres>,
        day: Date,
        account: &str,
        statement: &Statement,
        controls: &StatementControls,
        said: &StatementIssue,
        recheck: bool,
    ) -> Result<Keeping, sqlx::Error> {
        let latest: Option<(i32, Option<String>, Option<i32>)> = sqlx::query_as(
            "SELECT revision, document, bank_sequence FROM bank_statement WHERE day = $1 \
             ORDER BY revision DESC LIMIT 1",
        )
        .bind(day)
        .fetch_optional(&mut **transaction)
        .await?;
        let mut same_content = false;
        if let Some((latest, document, sequence)) = &latest {
            same_content =
                Self::same_as_kept(transaction, day, *latest, statement, !recheck).await?;
            let same_issue = document.as_ref() == Some(&controls.document)
                && *sequence == Some(controls.sequence);
            if !recheck || (same_content && same_issue) {
                return Ok(Keeping::NotCorrected { new_revision: None });
            }
        }
        let revision = latest
            .map_or(0, |(latest, ..)| latest)
            .checked_add(1)
            .ok_or_else(|| {
                sqlx::Error::Protocol("the statement revision is out of range".to_owned())
            })?;
        let line_count = i32::try_from(statement.lines.len())
            .map_err(|error| sqlx::Error::Encode(error.into()))?;
        sqlx::query(
            "INSERT INTO bank_statement (day, revision, account, opening_balance, closing_balance, line_count, \
               document, bank_sequence, control_credits, control_debits, digest) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9::numeric, $10::numeric, $11)",
        )
        .bind(day)
        .bind(revision)
        .bind(account)
        .bind(statement.opening_balance)
        .bind(statement.closing_balance)
        .bind(line_count)
        .bind(&controls.document)
        .bind(controls.sequence)
        .bind(controls.credits.to_string())
        .bind(controls.debits.to_string())
        .bind(said.digest.as_slice())
        .execute(&mut **transaction)
        .await?;
        for line in &statement.lines {
            sqlx::query(
                "INSERT INTO bank_statement_line (day, revision, transaction_number, request_id, amount, booked_at) \
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(day)
            .bind(revision)
            .bind(line.transaction_number)
            .bind(&line.request_id)
            .bind(line.amount)
            .bind(line.booked_at)
            .execute(&mut **transaction)
            .await?;
        }
        Ok(if same_content {
            Keeping::NotCorrected {
                new_revision: Some(revision),
            }
        } else {
            Keeping::Corrected
        })
    }

    async fn rechecked(
        transaction: &mut Transaction<'_, Postgres>,
        day: Date,
        revision: Option<i32>,
        judged: Option<(RunOutcome, &Tally)>,
    ) -> Result<StatementRun, StoreFailed> {
        let (outcome, matched, differences) = match judged {
            Some((outcome, tally)) => (
                Some(outcome.name()),
                Some(tally.matched),
                Some(tally.differences),
            ),
            None => (None, None, None),
        };
        let row = sqlx::query_as::<_, RunRow>(concat!(
            "UPDATE bank_statement_run SET rechecks = rechecks + 1, last_rechecked_at = now(), \
               outcome = coalesce($2, outcome), matched = coalesce($3, matched), \
               differences = coalesce($4, differences), revision = coalesce($5, revision) \
             WHERE day = $1 RETURNING ",
            run_columns!()
        ))
        .bind(day)
        .bind(outcome)
        .bind(matched)
        .bind(differences)
        .bind(revision)
        .fetch_one(&mut **transaction)
        .await
        .map_err(failed)?;
        StatementRun::try_from(row)
    }

    async fn evidence(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        day: Date,
        account: &str,
    ) -> Result<Vec<EvidenceRow>, sqlx::Error> {
        sqlx::query_as::<_, EvidenceRow>(concat!(statement_transfers!(),
            "of_the_day AS ( \
               SELECT request_id FROM bank_statement_line_in_force WHERE day = $1 \
               UNION SELECT request_id FROM transfers \
                 WHERE requested_at >= (($1::date - 1)::timestamp AT TIME ZONE $3) \
                   AND requested_at < (($1::date + 1)::timestamp AT TIME ZONE $3) \
             ), asked AS ( \
               SELECT request_id FROM of_the_day \
               UNION SELECT request_id FROM bank_statement_difference WHERE state <> 'RESOLVED' \
             ) \
             SELECT asked.request_id, transfer.status, \
               asked.request_id IN (SELECT request_id FROM of_the_day) AS of_the_day, \
               CASE WHEN transfer.to_bank_account_number = $2 THEN transfer.amount \
                    WHEN transfer.from_bank_account_number = $2 THEN -transfer.amount END AS our_amount, \
               coalesce((SELECT array_agg(line.amount ORDER BY line.transaction_number) \
                 FROM bank_statement_line_in_force line WHERE line.request_id = asked.request_id), '{}') AS bank_amounts, \
               coalesce(EXISTS (SELECT 1 FROM bank_statement statement \
                 WHERE statement.day = (transfer.requested_at AT TIME ZONE $3)::date + 1), false) AS window_closed \
             FROM asked LEFT JOIN transfers transfer ON transfer.request_id = asked.request_id
               AND (transfer.transaction_number IS NULL OR NOT EXISTS (
                    SELECT FROM bank_statement_line_in_force l WHERE l.request_id = asked.request_id
                    AND l.transaction_number <> transfer.transaction_number)) \
             ORDER BY asked.request_id"),
        )
        .bind(day)
        .bind(account)
        .bind(self.zone.name())
        .bind(crate::COMPANY_BANK_ACCOUNT_NUMBER)
        .fetch_all(&mut **transaction)
        .await
    }
}

fn ours(row: &EvidenceRow) -> Result<Option<Ours>, StoreFailed> {
    row.status
        .as_deref()
        .map(|status| {
            TransferStatus::named(status)
                .map(|status| Ours {
                    status,
                    amount: row.our_amount.unwrap_or_default(),
                })
                .ok_or_else(|| unknown("status", status))
        })
        .transpose()
}

#[derive(FromRow)]
struct BalanceRow {
    revision: i32,
    cut_off: OffsetDateTime,
    closing_balance: i64,
    statement_differences: i64,
    booked_after_the_cut_off: i64,
    before_the_first_statement: i64,
    moved_remittances: i64,
    moved_payouts: i64,
    moved_other: i64,
}

impl From<BalanceRow> for BankBalance {
    fn from(row: BalanceRow) -> Self {
        Self {
            revision: row.revision,
            cut_off: row.cut_off,
            closing_balance: row.closing_balance,
            statement_differences: row.statement_differences,
            booked_after_the_cut_off: row.booked_after_the_cut_off,
            before_the_first_statement: row.before_the_first_statement,
            moved_remittances: row.moved_remittances,
            moved_payouts: row.moved_payouts,
            moved_other: row.moved_other,
        }
    }
}

impl StatementBooks for PgStatements {
    async fn has_statement(&self, day: Date) -> Result<bool, StoreFailed> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM bank_statement WHERE day = $1)")
            .bind(day)
            .fetch_one(self.database.pool())
            .await
            .map_err(failed)
    }

    async fn reconcile_day(
        &self,
        day: Date,
        fetched: Fetched,
        account: &str,
        asked: Asked,
        judge: fn(&Evidence) -> Finding,
    ) -> Result<Option<StatementRun>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(RECONCILIATION_LOCK)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let recheck = matches!(asked, Asked::ToRecheck { .. });
        if asked != Asked::ByAPerson {
            let expected = match asked {
                Asked::ToRecheck { revision, rechecks } => Some((revision, rechecks)),
                _ => None,
            };
            let current: Option<(i32, i32)> = sqlx::query_as(
                "SELECT revision, rechecks FROM bank_statement_run \
                 WHERE day = $1 AND reconciled_at IS NOT NULL FOR UPDATE",
            )
            .bind(day)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(failed)?;
            if current != expected {
                if let (Some((revision, _)), Fetched::Issued { statement, .. }) =
                    (current, &fetched)
                {
                    Self::same_as_kept(&mut transaction, day, revision, statement, true)
                        .await
                        .map_err(failed)?;
                }
                return Ok(None);
            }
        }
        match &fetched {
            Fetched::Missing(outcome) => {
                if !Self::is_kept(&mut transaction, day).await? {
                    let run =
                        Self::upsert_run(&mut transaction, day, *outcome, &Tally::default(), None)
                            .await?;
                    transaction.commit().await.map_err(failed)?;
                    return Ok(Some(run));
                }
            }
            Fetched::Issued {
                statement,
                controls,
                asked_at,
            } => {
                let said = StatementIssue::of(controls, statement);
                if recheck || !Self::is_kept(&mut transaction, day).await? {
                    let overtaken =
                        Self::overtaken(&mut transaction, account, day, *asked_at).await?;
                    if overtaken && recheck {
                        return Ok(None);
                    }
                    let disagrees = !overtaken
                        && Self::hear(&mut transaction, account, day, Said::Statement(&said))
                            .await?
                            .is_some();
                    if disagrees && recheck {
                        transaction.commit().await.map_err(failed)?;
                        return Ok(None);
                    }
                }
                let keeping = Self::keep_statement(
                    &mut transaction,
                    day,
                    account,
                    statement,
                    controls,
                    &said,
                    recheck,
                )
                .await
                .map_err(failed)?;
                if recheck && let Keeping::NotCorrected { new_revision } = keeping {
                    Self::rechecked(&mut transaction, day, new_revision, None).await?;
                    transaction.commit().await.map_err(failed)?;
                    return Ok(None);
                }
            }
            Fetched::Kept => {}
        }
        let revision: i32 =
            sqlx::query_scalar("SELECT max(revision) FROM bank_statement WHERE day = $1")
                .bind(day)
                .fetch_one(&mut *transaction)
                .await
                .map_err(failed)?;
        let reconciling = Reconciling {
            revision,
            corrected: recheck,
        };
        let mut tally = Tally::default();
        for row in self
            .evidence(&mut transaction, day, account)
            .await
            .map_err(failed)?
        {
            let finding = judge(&Evidence {
                request_id: row.request_id.clone(),
                ours: ours(&row)?,
                bank_amounts: row.bank_amounts.clone(),
                window_closed: row.window_closed,
            });
            note_finding(
                &mut transaction,
                day,
                reconciling,
                &row,
                finding,
                &mut tally,
            )
            .await
            .map_err(failed)?;
        }
        let outcome = if tally.differences > 0 {
            RunOutcome::DifferencesFound
        } else {
            RunOutcome::Matched
        };
        let run = if recheck {
            Self::rechecked(
                &mut transaction,
                day,
                Some(revision),
                Some((outcome, &tally)),
            )
            .await?
        } else {
            Self::upsert_run(&mut transaction, day, outcome, &tally, Some(revision)).await?
        };
        transaction.commit().await.map_err(failed)?;
        Ok(Some(run))
    }

    async fn local_now(&self) -> Result<PrimitiveDateTime, StoreFailed> {
        sqlx::query_scalar("SELECT (now() AT TIME ZONE $1)")
            .bind(self.zone.name())
            .fetch_one(self.database.pool())
            .await
            .map_err(failed)
    }

    async fn days_to_reconcile(&self, last_due: Date) -> Result<Vec<Date>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query(
            "INSERT INTO bank_statement_schedule (first_day) VALUES ($1) ON CONFLICT (only_row) DO NOTHING",
        )
        .bind(last_due)
        .execute(&mut *connection)
        .await
        .map_err(failed)?;
        sqlx::query_scalar(
            "SELECT due::date FROM bank_statement_schedule schedule, \
               generate_series(schedule.first_day, $1::date, interval '1 day') AS due \
             WHERE NOT EXISTS (SELECT 1 FROM bank_statement_run run \
               WHERE run.day = due::date AND run.reconciled_at IS NOT NULL) \
             ORDER BY due",
        )
        .bind(last_due)
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)
    }

    async fn days_to_list(
        &self,
        account: &str,
        last_due: Date,
        recheck_days: u32,
    ) -> Result<Vec<(Date, Date)>, StoreFailed> {
        sqlx::query_as(
            concat!("WITH watched AS ( \
               SELECT greatest($2::date - $3, first_day) AS from_day FROM bank_statement_schedule \
             ), newest AS ( \
               SELECT DISTINCT ON (day) day, account, document, bank_sequence FROM bank_statement \
               WHERE day <= $2 ORDER BY day, revision DESC \
             ), open AS ( \
               SELECT said.day, disagreeing_since, greatest(last_seen_at, tried_at) AS last_asked_at \
               FROM bank_statement_disagreement said \
               LEFT JOIN bank_statement_list_unanswered tried USING (account, day) \
               WHERE account = $1 AND said_by = 'LIST' AND resolved_at IS NULL \
             ), waiting AS ( \
               SELECT day FROM bank_statement_list_unanswered \
               WHERE account = $1 AND NOT (", asked_again!("tried_at", "unanswered_since"), ") \
             ), missing AS ( \
               SELECT day FROM newest WHERE account = $1 AND document IS NOT NULL \
                 AND NOT EXISTS (SELECT 1 FROM open WHERE open.day = newest.day) \
                 AND NOT EXISTS (SELECT 1 FROM bank_statement_issue issue \
                   WHERE issue.account = $1 AND issue.day = newest.day \
                     AND issue.sequence >= newest.bank_sequence) \
             ), whole AS ( \
               SELECT from_day FROM watched \
               WHERE EXISTS (SELECT 1 FROM generate_series(from_day, $2::date, interval '1 day') AS due \
                 WHERE due::date NOT IN (SELECT day FROM waiting) \
                   AND (due::date IN (SELECT day FROM missing) \
                     OR NOT EXISTS (SELECT 1 FROM bank_statement_listed_day listed \
                       WHERE listed.account = $1 AND listed.day = due::date \
                         AND listed.asked_at >= ((now() AT TIME ZONE $4)::date::timestamp AT TIME ZONE $4)))) \
             ), alone AS ( \
               SELECT day FROM missing WHERE day NOT IN (SELECT day FROM waiting) \
               UNION SELECT day FROM open WHERE ", asked_again!("last_asked_at", "disagreeing_since"), " \
             ) \
             SELECT from_day, $2::date AS to_day FROM whole \
             UNION ALL \
             SELECT day, day FROM alone WHERE NOT EXISTS (SELECT 1 FROM whole WHERE day BETWEEN from_day AND $2) \
             ORDER BY 1"),
        )
        .bind(account)
        .bind(last_due)
        .bind(i32::try_from(recheck_days).unwrap_or(i32::MAX))
        .bind(self.zone.name())
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)
    }

    async fn keep_issues(
        &self,
        account: &str,
        from: Date,
        to: Date,
        issues: &[StatementIssue],
        asked_at: OffsetDateTime,
    ) -> Result<(), StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(RECONCILIATION_LOCK)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let out_of_date: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM bank_statement_listed_day \
                 WHERE account = $1 AND day BETWEEN $2 AND $3 AND heard_at >= $4) \
               OR EXISTS (SELECT 1 FROM bank_statement \
                 WHERE account = $1 AND day BETWEEN $2 AND $3 AND received_at >= $4)",
        )
        .bind(account)
        .bind(from)
        .bind(to)
        .bind(asked_at)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        if out_of_date {
            return Ok(());
        }
        let days = successors(Some(from), |day| day.next_day()).take_while(|day| *day <= to);
        for day in days {
            let said = Said::List(issues.iter().find(|issue| issue.day == day));
            let agrees = Self::hear(&mut transaction, account, day, said)
                .await?
                .is_none();
            if agrees && let Some(issue) = said.issue() {
                sqlx::query(
                    "INSERT INTO bank_statement_issue (account, day, sequence, document, digest, closing_balance) \
                     VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (account, day, sequence) DO NOTHING",
                )
                .bind(account)
                .bind(day)
                .bind(issue.sequence)
                .bind(&issue.document)
                .bind(issue.digest.as_slice())
                .bind(issue.closing_balance)
                .execute(&mut *transaction)
                .await
                .map_err(failed)?;
            }
            sqlx::query(
                "INSERT INTO bank_statement_listed_day (account, day, asked_at, heard_at) \
                 VALUES ($1, $2, $3, clock_timestamp()) \
                 ON CONFLICT (account, day) DO UPDATE SET asked_at = EXCLUDED.asked_at, \
                   heard_at = EXCLUDED.heard_at",
            )
            .bind(account)
            .bind(day)
            .bind(asked_at)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        }
        sqlx::query(
            "DELETE FROM bank_statement_list_unanswered WHERE account = $1 AND day BETWEEN $2 AND $3",
        )
        .bind(account)
        .bind(from)
        .bind(to)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)
    }

    async fn list_was_not_read(
        &self,
        account: &str,
        from: Date,
        to: Date,
        asked_at: OffsetDateTime,
    ) -> Result<(), StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(RECONCILIATION_LOCK)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        sqlx::query(
            "INSERT INTO bank_statement_list_unanswered (account, day, unanswered_since, tried_at) \
             SELECT $1, asked::date, at, at \
             FROM clock_timestamp() AS at, generate_series($2::date, $3::date, interval '1 day') AS asked \
             WHERE NOT EXISTS (SELECT 1 FROM bank_statement_listed_day listed \
               WHERE listed.account = $1 AND listed.day = asked::date AND listed.heard_at >= $4) \
             ON CONFLICT (account, day) DO UPDATE SET tried_at = EXCLUDED.tried_at",
        )
        .bind(account)
        .bind(from)
        .bind(to)
        .bind(asked_at)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)
    }

    async fn recheck_got_no_statement(&self, day: Date) -> Result<(), StoreFailed> {
        sqlx::query("UPDATE bank_statement_run SET last_tried_at = now() WHERE day = $1")
            .bind(day)
            .execute(self.database.pool())
            .await
            .map(|_| ())
            .map_err(failed)
    }

    async fn clock(&self) -> Result<OffsetDateTime, StoreFailed> {
        sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(self.database.pool())
            .await
            .map_err(failed)
    }

    async fn issues(
        &self,
        account: &str,
        from: Date,
        to: Date,
    ) -> Result<IssuesInForce, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let issues: Vec<ListedRow> = sqlx::query_as(
            "SELECT DISTINCT ON (issue.day) issue.day, issue.sequence, issue.document, issue.digest, \
               issue.closing_balance, listed.asked_at AS listed_at \
             FROM bank_statement_issue issue \
             JOIN bank_statement_listed_day listed USING (account, day) \
             WHERE issue.account = $1 AND issue.day BETWEEN $2 AND $3 \
               AND NOT EXISTS (SELECT 1 FROM bank_statement_disagreement open \
                 WHERE open.account = issue.account AND issue.day IN (open.day, open.held_day) AND open.resolved_at IS NULL) \
             ORDER BY issue.day, issue.sequence DESC",
        )
        .bind(account)
        .bind(from)
        .bind(to)
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?;
        let disagreements: Vec<(Date, String, String, OffsetDateTime)> = sqlx::query_as(
            "SELECT named.day, said_by, kind, min(disagreeing_since) FROM bank_statement_disagreement open \
             CROSS JOIN LATERAL (VALUES (open.day), (open.held_day)) AS named (day) \
             WHERE account = $1 AND named.day BETWEEN $2 AND $3 AND resolved_at IS NULL \
             GROUP BY named.day, said_by, kind ORDER BY named.day, said_by, kind",
        )
        .bind(account)
        .bind(from)
        .bind(to)
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?;
        Ok(IssuesInForce {
            issues: issues
                .into_iter()
                .map(|row| {
                    Ok(ListedIssue {
                        issue: row.issue.try_into()?,
                        listed_at: row.listed_at,
                    })
                })
                .collect::<Result<_, _>>()?,
            disagreements: disagreements
                .into_iter()
                .map(|(day, said_by, kind, first_seen_at)| {
                    Ok(OpenDisagreement {
                        day,
                        said_by: SaidBy::named(&said_by)
                            .ok_or_else(|| unknown("said_by", &said_by))?,
                        kind: DisagreementKind::named(&kind)
                            .ok_or_else(|| unknown("kind", &kind))?,
                        first_seen_at,
                    })
                })
                .collect::<Result<_, _>>()?,
        })
    }

    async fn in_force(
        &self,
        account: &str,
        day: Date,
    ) -> Result<Option<StatementInForce>, StoreFailed> {
        let Some(row) = Self::newest(self.database.pool(), account, day).await? else {
            return Ok(None);
        };
        let total = |column: &str, text: &str| text.parse().map_err(|_| unknown(column, text));
        Ok(Some(StatementInForce {
            revision: row.revision,
            controls: StatementControls {
                account: account.to_owned(),
                day,
                sequence: row.bank_sequence,
                line_count: i64::from(row.line_count),
                credits: total("control_credits", &row.control_credits)?,
                debits: total("control_debits", &row.control_debits)?,
                document: row.document,
            },
            opening_balance: row.opening_balance,
            closing_balance: row.closing_balance,
        }))
    }

    async fn lines_in_force(
        &self,
        account: &str,
        day: Date,
        revision: i32,
        after: Option<i64>,
        limit: i64,
    ) -> Result<LinesInForce, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let Some(row) = Self::newest(&mut *connection, account, day).await? else {
            return Ok(LinesInForce::NoStatement);
        };
        if row.revision != revision {
            return Ok(LinesInForce::Replaced);
        }
        sqlx::query_as::<_, LineRow>(
            "SELECT transaction_number, request_id, amount, booked_at FROM bank_statement_line \
             WHERE day = $1 AND revision = $2 AND ($3::bigint IS NULL OR transaction_number > $3) \
             ORDER BY transaction_number LIMIT $4",
        )
        .bind(day)
        .bind(row.revision)
        .bind(after)
        .bind(limit)
        .fetch_all(&mut *connection)
        .await
        .map(|rows| LinesInForce::Lines(rows.into_iter().map(StatementLine::from).collect()))
        .map_err(failed)
    }

    async fn recount(&self, last_due: Date) -> Result<(), StoreFailed> {
        let (open, behind, disagreements): (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM bank_statement_difference WHERE state <> 'RESOLVED'), \
             (SELECT count(*) FROM bank_statement_schedule schedule, \
                generate_series(schedule.first_day, $1::date, interval '1 day') AS due \
              WHERE NOT EXISTS (SELECT 1 FROM bank_statement_run run \
                WHERE run.day = due::date AND run.reconciled_at IS NOT NULL)), \
             (SELECT count(*) FROM bank_statement_disagreement WHERE resolved_at IS NULL)",
        )
        .bind(last_due)
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)?;
        self.gauges.differences_open.set(open);
        self.gauges.days_not_reconciled.set(behind);
        self.gauges.disagreements_open.set(disagreements);
        Ok(())
    }

    async fn runs(
        &self,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<StatementRun>, StoreFailed> {
        sqlx::query_as::<_, RunRow>(concat!(
            "SELECT ",
            run_columns!(),
            " FROM bank_statement_run WHERE ($1::bigint IS NULL OR run_id < $1) \
             ORDER BY run_id DESC LIMIT $2"
        ))
        .bind(before)
        .bind(limit)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)?
        .into_iter()
        .map(StatementRun::try_from)
        .collect()
    }

    async fn differences(
        &self,
        unresolved_only: bool,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<Difference>, StoreFailed> {
        sqlx::query_as::<_, DifferenceRow>(concat!(
            "SELECT ",
            difference_columns!(),
            " FROM bank_statement_difference \
             WHERE (NOT $1 OR state <> 'RESOLVED') AND ($2::bigint IS NULL OR difference_id < $2) \
             ORDER BY difference_id DESC LIMIT $3"
        ))
        .bind(unresolved_only)
        .bind(before)
        .bind(limit)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)?
        .into_iter()
        .map(Difference::try_from)
        .collect()
    }

    async fn difference_changes(
        &self,
        difference_id: i64,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Option<Vec<DifferenceChange>>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let found: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM bank_statement_difference WHERE difference_id = $1)",
        )
        .bind(difference_id)
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)?;
        if !found {
            return Ok(None);
        }
        sqlx::query_as::<_, ChangeRow>(
            "SELECT change_id, difference_id, action, state_before, state_after, changed_by, staff, \
             reason_code, reason, reference, service, revision, changed_at \
             FROM bank_statement_difference_change \
             WHERE difference_id = $1 AND ($2::bigint IS NULL OR change_id < $2) \
             ORDER BY change_id DESC LIMIT $3",
        )
        .bind(difference_id)
        .bind(before)
        .bind(limit)
        .fetch_all(&mut *connection)
        .await
        .map(|rows| Some(rows.into_iter().map(DifferenceChange::from).collect()))
        .map_err(failed)
    }

    async fn act(
        &self,
        difference_id: i64,
        action: DifferenceAction,
        by: &StaffReason,
    ) -> Result<Difference, ActFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let state: Option<String> = sqlx::query_scalar(
            "SELECT state FROM bank_statement_difference WHERE difference_id = $1 FOR UPDATE",
        )
        .bind(difference_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        let Some(state) = state else {
            return Err(ActFailed::NotFound);
        };
        let state = DifferenceState::named(&state).ok_or_else(|| unknown("state", &state))?;
        if !action.allowed_from(state) {
            return Err(ActFailed::NotAllowed(state));
        }
        let after = action.state_after();
        let row = sqlx::query_as::<_, DifferenceRow>(concat!(
            "UPDATE bank_statement_difference SET state = $2, \
               resolution = CASE WHEN $2 = 'RESOLVED' THEN 'RESOLVED_BY_STAFF' END, \
               resolved_at = CASE WHEN $2 = 'RESOLVED' THEN now() END \
             WHERE difference_id = $1 RETURNING ",
            difference_columns!()
        ))
        .bind(difference_id)
        .bind(after.name())
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO bank_statement_difference_change \
             (difference_id, action, state_before, state_after, changed_by, staff, reason_code, reason, reference) \
             VALUES ($1, $2, $3, $4, 'STAFF', $5, $6, $7, $8)",
        )
        .bind(difference_id)
        .bind(action.name())
        .bind(state.name())
        .bind(after.name())
        .bind(&by.staff)
        .bind(&by.code)
        .bind(&by.note)
        .bind(&by.reference)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(Difference::try_from(row)?)
    }

    async fn first_day(&self) -> Result<Option<Date>, StoreFailed> {
        sqlx::query_scalar("SELECT first_day FROM bank_statement_schedule")
            .fetch_optional(self.database.pool())
            .await
            .map_err(failed)
    }

    async fn outcome_of(&self, day: Date) -> Result<Option<RunOutcome>, StoreFailed> {
        let outcome: Option<String> =
            sqlx::query_scalar("SELECT outcome FROM bank_statement_run WHERE day = $1")
                .bind(day)
                .fetch_optional(self.database.pool())
                .await
                .map_err(failed)?;
        outcome
            .map(|outcome| RunOutcome::named(&outcome).ok_or_else(|| unknown("outcome", &outcome)))
            .transpose()
    }

    async fn balance_of(
        &self,
        day: Date,
        account: &str,
    ) -> Result<Option<BankBalance>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let row = sqlx::query_as::<_, BalanceRow>(concat!(statement_transfers!(),
            "bounds AS ( \
               SELECT (($1::date + 1)::timestamp AT TIME ZONE $3) AS cut_off, \
                 ($1::date::timestamp AT TIME ZONE $3) AS day_start, \
                 first.day AS first_day, (first.day::timestamp AT TIME ZONE $3) AS first_start \
               FROM (SELECT min(day) AS day FROM bank_statement_in_force) first \
             ), moved AS ( \
               SELECT transfer.request_id, transfer.requested_at, transfer.payout, \
                 CASE WHEN transfer.to_bank_account_number = $2 THEN transfer.amount \
                      WHEN transfer.from_bank_account_number = $2 THEN -transfer.amount \
                      ELSE 0 END AS amount \
               FROM transfers transfer, bounds \
               WHERE transfer.status IN ('SUCCEEDED', 'REFUSED_BUT_MOVED') \
                 AND transfer.requested_at < bounds.cut_off \
             ), lines AS ( \
               SELECT request_id, sum(amount) AS amount FROM bank_statement_line_in_force \
               WHERE day <= $1 GROUP BY request_id \
             ), recent AS ( \
               SELECT moved.* FROM moved, bounds \
               WHERE moved.requested_at >= bounds.first_start \
                  OR moved.request_id IN (SELECT request_id FROM lines) \
             ), gaps AS ( \
               SELECT coalesce(recent.amount, 0) - coalesce(lines.amount, 0) AS gap, \
                 coalesce(lines.request_id IS NULL AND recent.requested_at >= bounds.day_start, false) AS after_the_cut_off \
               FROM recent FULL JOIN lines ON lines.request_id = recent.request_id, bounds \
             ) \
             SELECT statement.revision, bounds.cut_off, statement.closing_balance, \
               (SELECT coalesce(sum(gap) FILTER (WHERE NOT after_the_cut_off), 0) FROM gaps)::bigint AS statement_differences, \
               (SELECT coalesce(sum(gap) FILTER (WHERE after_the_cut_off), 0) FROM gaps)::bigint AS booked_after_the_cut_off, \
               ((SELECT coalesce(sum(amount), 0) FROM moved \
                  WHERE request_id NOT IN (SELECT request_id FROM recent)) - first.opening_balance)::bigint \
                 AS before_the_first_statement, \
               (SELECT coalesce(sum(amount), 0) FROM moved \
                  WHERE request_id LIKE 'remittance-%' AND NOT payout)::bigint \
                 AS moved_remittances, \
               (SELECT coalesce(sum(amount), 0) FROM moved \
                  WHERE payout)::bigint AS moved_payouts, \
               (SELECT coalesce(sum(amount), 0) FROM moved \
                  WHERE request_id NOT LIKE 'remittance-%' AND NOT payout)::bigint AS moved_other \
             FROM bounds \
             JOIN bank_statement_in_force statement ON statement.day = $1 \
             JOIN bank_statement_in_force first ON first.day = bounds.first_day \
             WHERE EXISTS (SELECT 1 FROM bank_statement_run run \
                 WHERE run.day = $1 AND run.reconciled_at IS NOT NULL) \
               AND (SELECT count(*) FROM bank_statement_in_force \
                 WHERE day BETWEEN bounds.first_day AND $1) = $1::date - bounds.first_day + 1"),
        )
        .bind(day)
        .bind(account)
        .bind(self.zone.name())
        .bind(crate::COMPANY_BANK_ACCOUNT_NUMBER)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(row.map(BankBalance::from))
    }

    async fn days_to_recheck(
        &self,
        last_due: Date,
        days: u32,
    ) -> Result<Vec<(Date, i32, i32)>, StoreFailed> {
        sqlx::query_as(concat!(
            "SELECT run.day, run.revision, run.rechecks FROM bank_statement_run run \
             LEFT JOIN bank_statement_disagreement open \
               ON open.day = run.day AND open.said_by = 'STATEMENT' AND open.resolved_at IS NULL \
             WHERE run.reconciled_at IS NOT NULL \
               AND (",
            asked_again!(
                "greatest(open.last_seen_at, CASE WHEN open.day IS NOT NULL THEN run.last_tried_at END)",
                "open.disagreeing_since"
            ),
            " \
               OR open.day IS NULL AND ( \
                 $2 > 0 AND run.day BETWEEN $1::date - $2 AND $1::date \
                 AND coalesce(run.last_rechecked_at, run.reconciled_at) \
                   < ((now() AT TIME ZONE $3)::date::timestamp AT TIME ZONE $3) \
                 OR EXISTS (SELECT 1 FROM bank_statement kept \
                   JOIN bank_statement_issue issue \
                     ON issue.account = kept.account AND issue.day = kept.day \
                   WHERE kept.day = run.day AND kept.revision = run.revision \
                     AND (issue.sequence > coalesce(kept.bank_sequence, 0) \
                       OR issue.sequence = kept.bank_sequence \
                         AND (issue.document, issue.digest, issue.closing_balance) \
                           <> (kept.document, kept.digest, kept.closing_balance)) \
                     AND (run.last_tried_at < issue.first_listed_at OR ",
            asked_again!("run.last_tried_at", "issue.first_listed_at"),
            ")))) \
             ORDER BY run.day"
        ))
        .bind(last_due)
        .bind(i32::try_from(days).unwrap_or(i32::MAX))
        .bind(self.zone.name())
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)
    }

    async fn revisions(&self, day: Date) -> Result<Vec<StatementRevision>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let kept: Vec<(i32, OffsetDateTime)> = sqlx::query_as(
            "SELECT revision, received_at FROM bank_statement WHERE day = $1 ORDER BY revision DESC",
        )
        .bind(day)
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?;
        let in_force = kept.first().map(|(revision, _)| *revision);
        let mut revisions = Vec::with_capacity(kept.len());
        for (revision, received_at) in kept {
            if let Some(statement) = Self::kept_revision(&mut transaction, day, revision)
                .await
                .map_err(failed)?
            {
                revisions.push(StatementRevision {
                    day,
                    revision,
                    received_at,
                    in_force: Some(revision) == in_force,
                    statement,
                });
            }
        }
        transaction.commit().await.map_err(failed)?;
        Ok(revisions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_total_may_exceed_the_balance_range_before_its_last_booking() {
        let mut row = EvidenceRow {
            request_id: "one-request".to_owned(),
            status: None,
            our_amount: None,
            bank_amounts: vec![i64::MAX, 1, -1],
            window_closed: true,
            of_the_day: true,
        };
        let kind = DifferenceKind::BookedTwiceAtTheBank;
        let facts = Facts::of(kind, &row).unwrap();
        assert_eq!(facts.bank_amount, Some(i64::MAX));
        row.bank_amounts.pop();
        assert!(Facts::of(kind, &row).is_err());
        row.bank_amounts = vec![i64::MIN, -1];
        assert!(Facts::of(kind, &row).is_err());
    }
}
