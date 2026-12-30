use jaypay_common::database::Database;
use sqlx::PgConnection;
use time::OffsetDateTime;

use super::lock_budget;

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
    sqlx::query(
        "INSERT INTO single_payout_grant_closure (staff, reason_code, reason, reference, service) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (closed) DO NOTHING",
    )
    .bind(by.staff)
    .bind(by.reason_code)
    .bind(by.reason)
    .bind(by.reference)
    .bind(by.service)
    .execute(&mut *tx)
    .await?;
    let closed_at = sqlx::query_scalar("SELECT closed_at FROM single_payout_grant_closure")
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(closed_at)
}
