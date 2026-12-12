use jaypay_common::{instant::text, staff::StaffReason};
use serde::Serialize;
use sqlx::{PgPool, Row};
use time::OffsetDateTime;
use tracing::error;

use crate::domain::NotPosted;

pub const MOST_ENTRIES_NOT_POSTED: i64 = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryNotPosted {
    pub defect_id: i64,
    pub entry_key: String,
    pub reason: String,
    pub met_at: String,
    pub times: i64,
    pub first_at: String,
    pub last_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EntriesNotPosted {
    pub entries: Vec<EntryNotPosted>,
    pub more: bool,
}

pub async fn note(pool: &PgPool, defect: &NotPosted, met_at: &str) {
    let noted = sqlx::query(
        "INSERT INTO entry_not_posted (entry_key, reason, met_at) VALUES ($1, $2, $3) \
         ON CONFLICT (entry_key, reason, met_at) WHERE closed_at IS NULL \
         DO UPDATE SET times = entry_not_posted.times + 1, last_at = now()",
    )
    .bind(&defect.entry_key)
    .bind(defect.reason.name())
    .bind(met_at)
    .execute(pool)
    .await;
    if let Err(failure) = noted {
        error!(
            entry_key = defect.entry_key,
            reason = defect.reason.name(),
            met_at,
            %failure,
            "An entry that cannot be posted was not written to entry_not_posted"
        );
    }
}

pub async fn newest(pool: &PgPool) -> Result<EntriesNotPosted, sqlx::Error> {
    let mut entries: Vec<EntryNotPosted> = sqlx::query(
        "SELECT defect_id, entry_key, reason, met_at, times, first_at, last_at \
         FROM entry_not_posted WHERE closed_at IS NULL \
         ORDER BY last_at DESC, defect_id DESC LIMIT $1",
    )
    .bind(MOST_ENTRIES_NOT_POSTED + 1)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|row| EntryNotPosted {
        defect_id: row.get("defect_id"),
        entry_key: row.get("entry_key"),
        reason: row.get("reason"),
        met_at: row.get("met_at"),
        times: row.get("times"),
        first_at: text(row.get::<OffsetDateTime, _>("first_at")),
        last_at: text(row.get::<OffsetDateTime, _>("last_at")),
    })
    .collect();
    let more = entries.len() as i64 > MOST_ENTRIES_NOT_POSTED;
    entries.truncate(MOST_ENTRIES_NOT_POSTED as usize);
    Ok(EntriesNotPosted { entries, more })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Closed {
    Closed,
    ClosedBefore,
    NotFound,
}

pub async fn close(pool: &PgPool, defect_id: i64, by: &StaffReason) -> Result<Closed, sqlx::Error> {
    let closed = sqlx::query(
        "UPDATE entry_not_posted SET closed_at = now(), closed_by = $2, closed_reason_code = $3, \
         closed_reason = $4, closed_reference = $5 WHERE defect_id = $1 AND closed_at IS NULL",
    )
    .bind(defect_id)
    .bind(&by.staff)
    .bind(by.code)
    .bind(&by.note)
    .bind(&by.reference)
    .execute(pool)
    .await?
    .rows_affected();
    if closed == 1 {
        return Ok(Closed::Closed);
    }
    let known: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM entry_not_posted WHERE defect_id = $1)")
            .bind(defect_id)
            .fetch_one(pool)
            .await?;
    Ok(if known {
        Closed::ClosedBefore
    } else {
        Closed::NotFound
    })
}
