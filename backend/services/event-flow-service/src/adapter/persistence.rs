use jaypay_common::database::Database;
use jaypay_common::instant::rounded_to_micros;
use sqlx::{Connection, PgConnection, Row, migrate::Migrator, postgres::PgRow};
use time::OffsetDateTime;
use tracing::{error, warn};

use crate::{
    application::{FlowStore, FlowsAsked, StoreFailed},
    domain::{
        Flow, FlowRef, FlowStatus, FlowStep, FlowSummary, FlowType, Outcome, RecordedStep,
        ReportedStep,
    },
};

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

pub struct PgFlows {
    database: Database,
}

impl PgFlows {
    pub fn new(database: Database) -> Self {
        Self { database }
    }
}

fn failed(failure: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&failure);
    let refused = failure
        .as_database_error()
        .and_then(|database| database.code())
        .is_some_and(|code| code.starts_with("22") || code.starts_with("23"));
    if refused {
        error!(error = %failure, "PostgreSQL refused a flow step");
        StoreFailed::Invalid
    } else {
        warn!(error = %failure, "The flow store failed");
        StoreFailed::Unavailable
    }
}

fn unreadable(column: &str) -> StoreFailed {
    error!(
        column,
        "A stored flow holds a value this version does not read"
    );
    StoreFailed::Invalid
}

fn text(row: &PgRow, column: &str) -> Result<String, StoreFailed> {
    row.try_get(column).map_err(failed)
}

fn parsed<T>(
    row: &PgRow,
    column: &'static str,
    parse: fn(&str) -> Option<T>,
) -> Result<T, StoreFailed> {
    parse(&text(row, column)?).ok_or_else(|| unreadable(column))
}

fn recorded_step(row: &PgRow) -> Result<RecordedStep, StoreFailed> {
    Ok(RecordedStep {
        step: parsed(row, "step", FlowStep::parse)?,
        service: text(row, "service")?,
        outcome: parsed(row, "outcome", Outcome::parse)?,
        reason: row.try_get("reason").map_err(failed)?,
        occurred_at: row.try_get("occurred_at").map_err(failed)?,
        membership_id: row.try_get("membership_id").map_err(failed)?,
        amount: row.try_get("amount").map_err(failed)?,
    })
}

fn summary(row: &PgRow) -> Result<FlowSummary, StoreFailed> {
    let flow_type = parsed(row, "flow_type", FlowType::parse)?;
    let failed_step: Option<String> = row.try_get("failed_step").map_err(failed)?;
    Ok(FlowSummary {
        flow: FlowRef::new(flow_type, &text(row, "flow_id")?)
            .ok_or_else(|| unreadable("flow_id"))?,
        status: parsed(row, "status", FlowStatus::parse)?,
        membership_id: row.try_get("membership_id").map_err(failed)?,
        amount: row.try_get("amount").map_err(failed)?,
        started_at: row.try_get("started_at").map_err(failed)?,
        updated_at: row.try_get("updated_at").map_err(failed)?,
        last_step: parsed(row, "last_step", FlowStep::parse)?,
        failed_step: failed_step
            .map(|step| FlowStep::parse(&step).ok_or_else(|| unreadable("failed_step")))
            .transpose()?,
        step_count: row.try_get("step_count").map_err(failed)?,
    })
}

async fn steps_of(
    connection: &mut PgConnection,
    flow: &FlowRef,
) -> Result<Vec<RecordedStep>, StoreFailed> {
    sqlx::query(
        "SELECT step, service, outcome, reason, occurred_at, membership_id, amount \
         FROM flow_step WHERE flow_type = $1 AND flow_id = $2",
    )
    .bind(flow.flow_type().as_str())
    .bind(flow.flow_id())
    .fetch_all(connection)
    .await
    .map_err(failed)?
    .iter()
    .map(recorded_step)
    .collect()
}

async fn save(connection: &mut PgConnection, summary: &FlowSummary) -> Result<(), StoreFailed> {
    sqlx::query(
        "INSERT INTO flow (flow_key, flow_type, flow_id, status, membership_id, amount, started_at, \
         updated_at, last_step, failed_step, step_count) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
         ON CONFLICT (flow_key) DO UPDATE SET flow_type = excluded.flow_type, flow_id = excluded.flow_id, \
         status = excluded.status, membership_id = excluded.membership_id, amount = excluded.amount, \
         started_at = excluded.started_at, updated_at = excluded.updated_at, last_step = excluded.last_step, \
         failed_step = excluded.failed_step, step_count = excluded.step_count",
    )
    .bind(summary.flow.key())
    .bind(summary.flow.flow_type().as_str())
    .bind(summary.flow.flow_id())
    .bind(summary.status.as_str())
    .bind(summary.membership_id.as_deref())
    .bind(summary.amount)
    .bind(summary.started_at)
    .bind(summary.updated_at)
    .bind(summary.last_step.as_str())
    .bind(summary.failed_step.map(FlowStep::as_str))
    .bind(summary.step_count)
    .execute(connection)
    .await
    .map_err(failed)?;
    Ok(())
}

impl FlowStore for PgFlows {
    async fn record(&self, reported: &ReportedStep) -> Result<(), StoreFailed> {
        let flow = reported.flow();
        let step = reported.step();
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let mut transaction = connection.begin().await.map_err(failed)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(flow.key())
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        sqlx::query(
            "INSERT INTO flow_step (flow_type, flow_id, step, service, outcome, reason, occurred_at, \
             membership_id, amount) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             ON CONFLICT (flow_type, flow_id, step) DO NOTHING",
        )
        .bind(flow.flow_type().as_str())
        .bind(flow.flow_id())
        .bind(step.step.as_str())
        .bind(&step.service)
        .bind(step.outcome.as_str())
        .bind(step.reason.as_deref())
        .bind(rounded_to_micros(step.occurred_at))
        .bind(step.membership_id.as_deref())
        .bind(step.amount)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let steps = steps_of(&mut transaction, flow).await?;
        if let Some(recorded) = Flow::of(flow.clone(), steps) {
            save(&mut transaction, &recorded.summary).await?;
        }
        transaction.commit().await.map_err(failed)
    }

    async fn steps(&self, flow: &FlowRef) -> Result<Vec<RecordedStep>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        steps_of(&mut connection, flow).await
    }

    async fn recent(
        &self,
        asked: &FlowsAsked,
        limit: i64,
    ) -> Result<Vec<FlowSummary>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let (before_start, before_key) = asked.before.clone().unzip();
        sqlx::query(
            "SELECT flow_type, flow_id, status, membership_id, amount, started_at, updated_at, last_step, \
             failed_step, step_count FROM flow \
             WHERE ($1::varchar IS NULL OR flow_type = $1) AND ($2::varchar IS NULL OR status = $2) \
             AND ($3::varchar IS NULL OR strpos(lower(flow_id), lower($3)) > 0 OR membership_id = $3) \
             AND ($4::timestamptz IS NULL OR started_at < $4 OR (started_at = $4 AND flow_key > $5)) \
             ORDER BY started_at DESC, flow_key LIMIT $6",
        )
        .bind(asked.flow_type.map(FlowType::as_str))
        .bind(asked.status.map(FlowStatus::as_str))
        .bind(asked.search.as_deref())
        .bind(before_start)
        .bind(before_key)
        .bind(limit)
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?
        .iter()
        .map(summary)
        .collect()
    }

    async fn forget_updated_before(&self, cutoff: OffsetDateTime) -> Result<u64, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let mut transaction = connection.begin().await.map_err(failed)?;
        sqlx::query(
            "DELETE FROM flow_step s WHERE EXISTS (SELECT 1 FROM flow f \
             WHERE f.flow_type = s.flow_type AND f.flow_id = s.flow_id AND f.updated_at < $1)",
        )
        .bind(cutoff)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let forgotten = sqlx::query("DELETE FROM flow WHERE updated_at < $1")
            .bind(cutoff)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?
            .rows_affected();
        transaction.commit().await.map_err(failed)?;
        Ok(forgotten)
    }
}
