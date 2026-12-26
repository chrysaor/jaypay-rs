use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use sqlx::{PgPool, Row as _, postgres::PgRow};
use uuid::Uuid;

use crate::domain::ledger_check::Row;

macro_rules! as_the_check_reads_it {
    () => {
        "SELECT remittance.remittance_id, remittance.remittance_type::text AS kind, \
         remittance.remittance_status::text AS status, remittance.from_membership_id AS sender, \
         remittance.to_membership_id AS receiver, remittance.amount, \
         EXISTS (SELECT 1 FROM review_action closed WHERE closed.remittance_id = remittance.remittance_id \
             AND closed.action = 'CLOSE_AS_NOT_PAID' AND closed.outcome = 'CLOSED_WITHOUT_THE_BANK') \
             AS closed_without_the_bank, \
         EXISTS (SELECT 1 FROM review_action acknowledged \
             WHERE acknowledged.remittance_id = remittance.remittance_id \
             AND acknowledged.action = 'ACKNOWLEDGE_REFUNDED_BUT_PAID') AS acknowledged_as_paid_after_the_refund, \
         remittance.refund_refusal::text AS refund_refusal, remittance.refunded_by_request_id::text AS refunded_by, \
         remittance.paid_after_refund, remittance.bank_claim_answered_at, remittance.updated_at \
         FROM remittance"
    };
}
pub(super) use as_the_check_reads_it;

pub const READ_DUE: &str = concat!(
    "SELECT listed.remittance_id AS listed_id, seen.*, to_jsonb(seen) AS as_read \
     FROM remittance_ledger_to_compare listed LEFT JOIN LATERAL (",
    as_the_check_reads_it!(),
    " WHERE remittance.remittance_id = listed.remittance_id) seen ON true \
     WHERE ($1::uuid IS NULL OR listed.remittance_id > $1) AND listed.remittance_id <= $2 \
     ORDER BY listed.remittance_id LIMIT $3"
);

pub const READ_LEFT: &str = concat!(
    "SELECT listed.remittance_id AS listed_id, seen.*, to_jsonb(seen) AS as_read \
     FROM remittance_ledger_to_compare listed \
     JOIN remittance_ledger_finding left_behind ON left_behind.named_id = listed.remittance_id::text \
         AND left_behind.kind = 'NOT_COMPARED' AND left_behind.last_pass_id = $1 AND left_behind.cleared_at IS NULL \
     LEFT JOIN LATERAL (",
    as_the_check_reads_it!(),
    " WHERE remittance.remittance_id = listed.remittance_id) seen ON true \
     WHERE ($2::uuid IS NULL OR listed.remittance_id > $2) \
     ORDER BY listed.remittance_id LIMIT $3"
);

pub const READ_THESE: &str = concat!(
    "SELECT seen.remittance_id AS listed_id, seen.*, to_jsonb(seen) AS as_read FROM (",
    as_the_check_reads_it!(),
    " WHERE remittance.remittance_id = ANY($1)) seen"
);

pub const OWN_AMONG: &str = "SELECT remittance_id FROM remittance WHERE remittance_id = ANY($1)";

#[derive(Clone, Debug, PartialEq)]
pub struct Read {
    pub row: Row,
    pub as_read: Value,
}

fn read(row: &PgRow) -> Result<(Uuid, Option<Read>), sqlx::Error> {
    let listed: Uuid = row.try_get("listed_id")?;
    let Some(id) = row.try_get::<Option<Uuid>, _>("remittance_id")? else {
        return Ok((listed, None));
    };
    let read = Read {
        row: Row {
            id,
            kind: row.try_get("kind")?,
            status: row.try_get("status")?,
            from: row.try_get("sender")?,
            to: row.try_get("receiver")?,
            amount: row.try_get("amount")?,
            closed_without_the_bank: row.try_get("closed_without_the_bank")?,
            acknowledged_as_paid_after_the_refund: row
                .try_get("acknowledged_as_paid_after_the_refund")?,
            refund_refusal: row.try_get("refund_refusal")?,
            refunded_by: row.try_get("refunded_by")?,
            paid_after_refund: row.try_get("paid_after_refund")?,
            bank_claim_answered_at: row.try_get("bank_claim_answered_at")?,
            updated_at: row.try_get("updated_at")?,
        },
        as_read: row.try_get("as_read")?,
    };
    Ok((listed, Some(read)))
}

fn at_most(size: usize) -> i64 {
    i64::try_from(size).unwrap_or(i64::MAX)
}

pub async fn read_due(
    pool: &PgPool,
    after: Option<Uuid>,
    until: Uuid,
    size: usize,
) -> Result<Vec<(Uuid, Option<Read>)>, sqlx::Error> {
    let rows = sqlx::query(READ_DUE)
        .bind(after)
        .bind(until)
        .bind(at_most(size))
        .fetch_all(pool)
        .await?;
    rows.iter().map(read).collect()
}

pub async fn read_left(
    pool: &PgPool,
    pass_id: i64,
    after: Option<Uuid>,
    size: usize,
) -> Result<Vec<(Uuid, Option<Read>)>, sqlx::Error> {
    let rows = sqlx::query(READ_LEFT)
        .bind(pass_id)
        .bind(after)
        .bind(at_most(size))
        .fetch_all(pool)
        .await?;
    rows.iter().map(read).collect()
}

pub async fn read_these(pool: &PgPool, ids: &[Uuid]) -> Result<BTreeMap<Uuid, Read>, sqlx::Error> {
    let rows = sqlx::query(READ_THESE).bind(ids).fetch_all(pool).await?;
    rows.iter()
        .map(|row| read(row).map(|(id, read)| Some((id, read?))))
        .filter_map(Result::transpose)
        .collect()
}

pub async fn own_among(pool: &PgPool, ids: &[Uuid]) -> Result<BTreeSet<Uuid>, sqlx::Error> {
    let own: Vec<Uuid> = sqlx::query_scalar(OWN_AMONG)
        .bind(ids)
        .fetch_all(pool)
        .await?;
    Ok(own.into_iter().collect())
}
