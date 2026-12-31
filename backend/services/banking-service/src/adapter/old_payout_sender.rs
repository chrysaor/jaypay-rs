use jaypay_common::database::Database;
use sqlx::PgConnection;
use time::OffsetDateTime;

use crate::domain::{BankTransfer, OldSenderClosure, StaffReason};

const BOOKINGS_AND_THE_CLOSURE: i64 = 1073;

pub(super) async fn closed_to(
    db: &mut PgConnection,
    transfer: &BankTransfer,
) -> Result<bool, sqlx::Error> {
    if !transfer.is_a_payout_of_the_old_sender() {
        return Ok(false);
    }
    sqlx::query("SELECT pg_advisory_xact_lock_shared($1)")
        .bind(BOOKINGS_AND_THE_CLOSURE)
        .execute(&mut *db)
        .await?;
    is_closed(db).await
}

pub(super) async fn is_closed(db: &mut PgConnection) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM old_payout_sender_closure)")
        .fetch_one(db)
        .await
}

pub(super) async fn refused(db: &mut PgConnection, request_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE old_payout_sender_closure SET refused = refused + 1, \
         last_refused_at = clock_timestamp(), last_refused_request_id = $1",
    )
    .bind(request_id)
    .execute(db)
    .await
    .map(drop)
}

pub async fn close(
    database: &Database,
    by: &StaffReason,
    service: &str,
) -> Result<OffsetDateTime, sqlx::Error> {
    let mut tx = database.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(BOOKINGS_AND_THE_CLOSURE)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO old_payout_sender_closure (staff, reason_code, reason, reference, service) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (closed) DO NOTHING",
    )
    .bind(&by.staff)
    .bind(&by.code)
    .bind(&by.note)
    .bind(by.reference.as_deref())
    .bind(service)
    .execute(&mut *tx)
    .await?;
    let closed_at = sqlx::query_scalar("SELECT closed_at FROM old_payout_sender_closure")
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(closed_at)
}

type Kept = (
    OffsetDateTime,
    String,
    String,
    Option<String>,
    String,
    i64,
    Option<OffsetDateTime>,
    Option<String>,
);

pub(super) async fn kept(database: &Database) -> Result<Option<OldSenderClosure>, sqlx::Error> {
    let kept: Option<Kept> = sqlx::query_as(
        "SELECT closed_at, staff, reason_code, reference, service, refused, last_refused_at, \
         last_refused_request_id FROM old_payout_sender_closure",
    )
    .fetch_optional(database.pool())
    .await?;
    Ok(kept.map(
        |(
            closed_at,
            staff,
            reason_code,
            reference,
            service,
            refused,
            last_refused_at,
            last_refused_request_id,
        )| OldSenderClosure {
            closed_at,
            staff,
            reason_code,
            reference,
            service,
            refused,
            last_refused_at,
            last_refused_request_id,
        },
    ))
}
