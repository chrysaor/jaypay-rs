use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;

use super::lock_budget;
use crate::adapter::payout_control::stop_of_the_staff_held;

pub struct Closing<'a> {
    pub staff: &'a str,
    pub reason_code: &'a str,
    pub reason: &'a str,
    pub reference: Option<&'a str>,
    pub service: &'a str,
}

pub(super) async fn closed(db: &mut PgConnection) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM single_payout_grant_closure)")
        .fetch_one(db)
        .await
}

pub(super) async fn refused(database: &Database, attempt_key: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE single_payout_grant_closure SET refused = refused + 1, \
         last_refused_at = clock_timestamp(), last_refused_attempt_key = $1",
    )
    .bind(attempt_key)
    .execute(database.pool())
    .await
    .map(drop)
}

pub async fn close_single_grants(
    database: &Database,
    by: &Closing<'_>,
) -> Result<OffsetDateTime, sqlx::Error> {
    let mut tx = lock_budget(database).await?;
    keep(&mut tx, by).await?;
    let closed_at = sqlx::query_scalar("SELECT closed_at FROM single_payout_grant_closure")
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(closed_at)
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct SingleGrantClosure {
    pub closed_at: OffsetDateTime,
    pub staff: String,
    pub reason_code: String,
    pub reference: Option<String>,
    pub service: String,
    pub refused: i64,
    pub last_refused_at: Option<OffsetDateTime>,
    pub last_refused_attempt_key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClosedUnderTheStop {
    Closed(SingleGrantClosure),
    PayoutsNotStopped,
    ControlNotRead,
}

const KEPT: &str = "SELECT closed_at, staff, reason_code, reference, service, refused, \
       last_refused_at, last_refused_attempt_key FROM single_payout_grant_closure";

pub async fn close_single_grants_under_the_stop(
    database: &Database,
    by: &Closing<'_>,
) -> Result<ClosedUnderTheStop, sqlx::Error> {
    let mut tx = lock_budget(database).await?;
    if let Some(kept) = sqlx::query_as(KEPT).fetch_optional(&mut *tx).await? {
        return Ok(ClosedUnderTheStop::Closed(kept));
    }
    match stop_of_the_staff_held(&mut tx).await? {
        None => return Ok(ClosedUnderTheStop::ControlNotRead),
        Some(None) => return Ok(ClosedUnderTheStop::PayoutsNotStopped),
        Some(Some(_)) => {}
    }
    keep(&mut tx, by).await?;
    let kept = sqlx::query_as(KEPT).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(ClosedUnderTheStop::Closed(kept))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SingleGrantClosureRead {
    pub closure: Option<SingleGrantClosure>,
    pub stopped_by_the_staff: bool,
}

pub async fn single_grant_closure(
    database: &Database,
) -> Result<SingleGrantClosureRead, sqlx::Error> {
    let closure = sqlx::query_as(KEPT).fetch_optional(database.pool()).await?;
    let stopped_by_the_staff = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM payout_block \
           WHERE closed_at IS NULL AND scope = 'GLOBAL' AND cause = 'STAFF')",
    )
    .fetch_one(database.pool())
    .await?;
    Ok(SingleGrantClosureRead {
        closure,
        stopped_by_the_staff,
    })
}

async fn keep(tx: &mut PgConnection, by: &Closing<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO single_payout_grant_closure (staff, reason_code, reason, reference, service) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (closed) DO NOTHING",
    )
    .bind(by.staff)
    .bind(by.reason_code)
    .bind(by.reason)
    .bind(by.reference)
    .bind(by.service)
    .execute(tx)
    .await
    .map(drop)
}
