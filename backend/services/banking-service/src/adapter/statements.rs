use jaypay_common::{database::Database, metrics::Gauge};
use sqlx::{FromRow, Postgres, Transaction};
use time::{Date, OffsetDateTime, PrimitiveDateTime};
use tracing::error;

use crate::{
    NAME,
    application::{ActFailed, Asked, Fetched, StatementBooks, StoreFailed},
    domain::{
        BankBalance, Difference, DifferenceAction, DifferenceChange, DifferenceKind,
        DifferenceState, Evidence, Finding, Ours, RunOutcome, STATEMENT_SERVICE_REASON_CODE,
        StaffReason, StatementRun, TransferStatus, day_text,
    },
};

const RECONCILIATION_LOCK: &str = "bank-statement-reconciliation";

pub struct StatementGauges {
    pub differences_open: Gauge,
    pub days_not_reconciled: Gauge,
}

pub struct PgStatements {
    database: Database,
    zone: String,
    gauges: StatementGauges,
}

impl PgStatements {
    pub fn new(database: Database, zone: &str, gauges: StatementGauges) -> Self {
        Self {
            database,
            zone: zone.to_owned(),
            gauges,
        }
    }
}

fn failed(failure: sqlx::Error) -> StoreFailed {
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
        })
    }
}

macro_rules! run_columns {
    () => {
        "run_id, day, outcome, attempts, matched, differences, first_tried_at, last_tried_at, reconciled_at"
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
            found_at: row.found_at,
            resolution: row.resolution,
            resolved_at: row.resolved_at,
        })
    }
}

macro_rules! difference_columns {
    () => {
        "difference_id, request_id, kind, state, day, our_status, our_amount, bank_amount, \
         bank_lines, found_at, resolution, resolved_at"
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
    fn of(kind: DifferenceKind, row: &EvidenceRow) -> Self {
        Self {
            kind,
            our_status: row.status.clone(),
            our_amount: row.status.as_ref().and(row.our_amount),
            bank_amount: (!row.bank_amounts.is_empty()).then(|| row.bank_amounts.iter().sum()),
            bank_lines: i32::try_from(row.bank_amounts.len()).unwrap_or(i32::MAX),
        }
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
         (difference_id, action, state_before, state_after, changed_by, reason_code, reason, service) \
         VALUES ($1, $2, $3, $4, 'SYSTEM', $5, $6, $7)",
    )
    .bind(difference_id)
    .bind(change.action)
    .bind(state_before)
    .bind(state_after.name())
    .bind(STATEMENT_SERVICE_REASON_CODE)
    .bind(change.reason)
    .bind(NAME)
    .execute(&mut **transaction)
    .await
    .map(|_| ())
}

async fn close_by_system(
    transaction: &mut Transaction<'_, Postgres>,
    unresolved: &Unresolved,
    resolution: &str,
    reason: String,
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
        },
    )
    .await
}

async fn open(
    transaction: &mut Transaction<'_, Postgres>,
    day: Date,
    request_id: &str,
    facts: &Facts,
) -> Result<(), sqlx::Error> {
    let difference_id: i64 = sqlx::query_scalar(
        "INSERT INTO bank_statement_difference \
         (request_id, kind, state, day, our_status, our_amount, bank_amount, bank_lines) \
         VALUES ($1, $2, 'OPEN', $3, $4, $5, $6, $7) RETURNING difference_id",
    )
    .bind(request_id)
    .bind(facts.kind.name())
    .bind(day)
    .bind(&facts.our_status)
    .bind(facts.our_amount)
    .bind(facts.bank_amount)
    .bind(facts.bank_lines)
    .fetch_one(&mut **transaction)
    .await?;
    note_system_change(
        transaction,
        difference_id,
        None,
        DifferenceState::Open,
        SystemChange {
            action: "FOUND",
            reason: format!(
                "The reconciliation of {} found {}",
                day_text(day),
                facts.kind.name()
            ),
        },
    )
    .await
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
                close_by_system(
                    transaction,
                    &unresolved,
                    "MATCHED_LATER",
                    format!(
                        "The reconciliation of {} found the transfer and the statement agree",
                        day_text(day)
                    ),
                )
                .await?;
            }
            return Ok(());
        }
        Finding::Differs(kind) => kind,
    };
    let facts = Facts::of(kind, row);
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
                "The reconciliation of {} found {} instead",
                day_text(day),
                kind.name()
            ),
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
    open(transaction, day, &row.request_id, &facts).await?;
    tally.count_difference(row);
    Ok(())
}

impl PgStatements {
    async fn upsert_run(
        transaction: &mut Transaction<'_, Postgres>,
        day: Date,
        outcome: RunOutcome,
        tally: &Tally,
    ) -> Result<StatementRun, StoreFailed> {
        let row = sqlx::query_as::<_, RunRow>(concat!(
            "INSERT INTO bank_statement_run AS run \
             (day, outcome, attempts, matched, differences, reconciled_at) \
             VALUES ($1, $2, 1, $3, $4, CASE WHEN $5 THEN now() END) \
             ON CONFLICT (day) DO UPDATE SET outcome = EXCLUDED.outcome, \
               attempts = run.attempts + 1, matched = EXCLUDED.matched, \
               differences = EXCLUDED.differences, last_tried_at = now(), \
               reconciled_at = EXCLUDED.reconciled_at \
             RETURNING ",
            run_columns!()
        ))
        .bind(day)
        .bind(outcome.name())
        .bind(tally.matched)
        .bind(tally.differences)
        .bind(outcome.reconciled())
        .fetch_one(&mut **transaction)
        .await
        .map_err(failed)?;
        StatementRun::try_from(row)
    }

    async fn keep_statement(
        transaction: &mut Transaction<'_, Postgres>,
        day: Date,
        account: &str,
        statement: &crate::domain::Statement,
    ) -> Result<(), sqlx::Error> {
        let kept = sqlx::query(
            "INSERT INTO bank_statement (day, account, opening_balance, closing_balance, line_count) \
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT (day) DO NOTHING",
        )
        .bind(day)
        .bind(account)
        .bind(statement.opening_balance)
        .bind(statement.closing_balance)
        .bind(i32::try_from(statement.lines.len()).unwrap_or(i32::MAX))
        .execute(&mut **transaction)
        .await?;
        if kept.rows_affected() == 0 {
            return Ok(());
        }
        for line in &statement.lines {
            sqlx::query(
                "INSERT INTO bank_statement_line (transaction_number, day, request_id, amount, booked_at) \
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT (transaction_number) DO NOTHING",
            )
            .bind(line.transaction_number)
            .bind(day)
            .bind(&line.request_id)
            .bind(line.amount)
            .bind(line.booked_at)
            .execute(&mut **transaction)
            .await?;
        }
        Ok(())
    }

    async fn evidence(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        day: Date,
        account: &str,
    ) -> Result<Vec<EvidenceRow>, sqlx::Error> {
        sqlx::query_as::<_, EvidenceRow>(
            "WITH of_the_day AS ( \
               SELECT request_id FROM bank_statement_line WHERE day = $1 \
               UNION SELECT request_id FROM bank_transfer \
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
                 FROM bank_statement_line line WHERE line.request_id = asked.request_id), '{}') AS bank_amounts, \
               coalesce(EXISTS (SELECT 1 FROM bank_statement statement \
                 WHERE statement.day = (transfer.requested_at AT TIME ZONE $3)::date + 1), false) AS window_closed \
             FROM asked LEFT JOIN bank_transfer transfer ON transfer.request_id = asked.request_id \
             ORDER BY asked.request_id",
        )
        .bind(day)
        .bind(account)
        .bind(&self.zone)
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
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(RECONCILIATION_LOCK)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        if asked == Asked::BySchedule {
            let reconciled: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM bank_statement_run WHERE day = $1 AND reconciled_at IS NOT NULL)",
            )
            .bind(day)
            .fetch_one(&mut *transaction)
            .await
            .map_err(failed)?;
            if reconciled {
                return Ok(None);
            }
        }
        match &fetched {
            Fetched::Missing(outcome) => {
                let kept: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM bank_statement WHERE day = $1)",
                )
                .bind(day)
                .fetch_one(&mut *transaction)
                .await
                .map_err(failed)?;
                if !kept {
                    let run = Self::upsert_run(&mut transaction, day, *outcome, &Tally::default())
                        .await?;
                    transaction.commit().await.map_err(failed)?;
                    return Ok(Some(run));
                }
            }
            Fetched::Issued(statement) => {
                Self::keep_statement(&mut transaction, day, account, statement)
                    .await
                    .map_err(failed)?;
            }
            Fetched::Kept => {}
        }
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
            note_finding(&mut transaction, day, &row, finding, &mut tally)
                .await
                .map_err(failed)?;
        }
        let outcome = if tally.differences > 0 {
            RunOutcome::DifferencesFound
        } else {
            RunOutcome::Matched
        };
        let run = Self::upsert_run(&mut transaction, day, outcome, &tally).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(run))
    }

    async fn local_now(&self) -> Result<PrimitiveDateTime, StoreFailed> {
        sqlx::query_scalar("SELECT (now() AT TIME ZONE $1)")
            .bind(&self.zone)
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

    async fn recount(&self, last_due: Date) -> Result<(), StoreFailed> {
        let (open, behind): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM bank_statement_difference WHERE state <> 'RESOLVED'), \
             (SELECT count(*) FROM bank_statement_schedule schedule, \
                generate_series(schedule.first_day, $1::date, interval '1 day') AS due \
              WHERE NOT EXISTS (SELECT 1 FROM bank_statement_run run \
                WHERE run.day = due::date AND run.reconciled_at IS NOT NULL))",
        )
        .bind(last_due)
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)?;
        self.gauges.differences_open.set(open);
        self.gauges.days_not_reconciled.set(behind);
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
             reason_code, reason, reference, service, changed_at \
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
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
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
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let row = sqlx::query_as::<_, BalanceRow>(
            "WITH bounds AS ( \
               SELECT (($1::date + 1)::timestamp AT TIME ZONE $3) AS cut_off, \
                 ($1::date::timestamp AT TIME ZONE $3) AS day_start, \
                 first.day AS first_day, (first.day::timestamp AT TIME ZONE $3) AS first_start \
               FROM (SELECT min(day) AS day FROM bank_statement) first \
             ), moved AS ( \
               SELECT transfer.request_id, transfer.requested_at, \
                 CASE WHEN transfer.to_bank_account_number = $2 THEN transfer.amount \
                      WHEN transfer.from_bank_account_number = $2 THEN -transfer.amount \
                      ELSE 0 END AS amount \
               FROM bank_transfer transfer, bounds \
               WHERE transfer.status IN ('SUCCEEDED', 'REFUSED_BUT_MOVED') \
                 AND transfer.requested_at < bounds.cut_off \
             ), lines AS ( \
               SELECT request_id, sum(amount) AS amount FROM bank_statement_line \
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
             SELECT bounds.cut_off, statement.closing_balance, \
               (SELECT coalesce(sum(gap) FILTER (WHERE NOT after_the_cut_off), 0) FROM gaps)::bigint AS statement_differences, \
               (SELECT coalesce(sum(gap) FILTER (WHERE after_the_cut_off), 0) FROM gaps)::bigint AS booked_after_the_cut_off, \
               ((SELECT coalesce(sum(amount), 0) FROM moved \
                  WHERE request_id NOT IN (SELECT request_id FROM recent)) - first.opening_balance)::bigint \
                 AS before_the_first_statement, \
               (SELECT coalesce(sum(amount), 0) FROM moved WHERE request_id LIKE 'remittance-%')::bigint \
                 AS moved_remittances, \
               (SELECT coalesce(sum(amount), 0) FROM moved WHERE request_id LIKE 'settlement-%')::bigint \
                 AS moved_payouts, \
               (SELECT coalesce(sum(amount), 0) FROM moved \
                  WHERE request_id NOT LIKE 'remittance-%' AND request_id NOT LIKE 'settlement-%')::bigint \
                 AS moved_other \
             FROM bounds \
             JOIN bank_statement statement ON statement.day = $1 \
             JOIN bank_statement first ON first.day = bounds.first_day \
             WHERE EXISTS (SELECT 1 FROM bank_statement_run run \
                 WHERE run.day = $1 AND run.reconciled_at IS NOT NULL) \
               AND (SELECT count(*) FROM bank_statement \
                 WHERE day BETWEEN bounds.first_day AND $1) = $1::date - bounds.first_day + 1",
        )
        .bind(day)
        .bind(account)
        .bind(&self.zone)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(row.map(BankBalance::from))
    }
}
