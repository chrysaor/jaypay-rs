use std::time::{Duration, Instant};

use jaypay_common::{database::Database, paging::Mark, staff::StaffReason};
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;

use super::{
    super::payout_control::{WAIT_OF_A_COMMAND, not_given, wait_at_most},
    begin,
};
use crate::domain::{
    CURRENCY,
    payout_limit::{LimitAsked, LimitRefused, LimitsNow},
};

pub struct LimitChange<'a> {
    pub key: &'a str,
    pub merchant_id: i64,
    pub asked: LimitAsked,
    pub by: &'a StaffReason,
}

#[derive(Debug, FromRow)]
pub struct KeptChange {
    pub change_number: i64,
    pub command_key: String,
    pub merchant_id: i64,
    pub currency: String,
    pub own_before: Option<i64>,
    pub own_after: Option<i64>,
    pub default_then: i64,
    pub staff: String,
    pub reason_code: String,
    pub reason: String,
    pub reference: Option<String>,
    pub changed_at: OffsetDateTime,
}

impl KeptChange {
    fn is_of(&self, change: &LimitChange<'_>) -> bool {
        (
            self.merchant_id,
            self.own_after,
            self.own_before,
            self.staff.as_str(),
            self.reason_code.as_str(),
            self.reason.as_str(),
            self.reference.as_deref(),
        ) == (
            change.merchant_id,
            change.asked.own,
            change.asked.seen,
            change.by.staff.as_str(),
            change.by.code,
            change.by.note.as_str(),
            change.by.reference.as_deref(),
        )
    }
}

pub enum LimitChanged {
    Kept(KeptChange),
    Refused(LimitRefused, MerchantLimit),
    OtherContent,
    NotCommitted,
}

#[derive(Clone, Copy, Debug, FromRow)]
pub struct MerchantLimit {
    pub own: Option<i64>,
    pub default_of_all: Option<i64>,
    pub largest_by_one_person: Option<i64>,
    pub smaller_total: Option<i64>,
}

impl MerchantLimit {
    pub fn default_now(self) -> i64 {
        self.default_of_all.unwrap_or(0)
    }

    pub fn applied(self) -> i64 {
        self.own.unwrap_or(self.default_now())
    }

    pub fn now(self) -> LimitsNow {
        LimitsNow {
            own: self.own,
            largest_by_one_person: self.largest_by_one_person.unwrap_or(0),
            smaller_total: self.smaller_total.unwrap_or(0),
        }
    }
}

pub async fn limit_of(
    connection: &mut PgConnection,
    merchant_id: i64,
) -> Result<MerchantLimit, sqlx::Error> {
    sqlx::query_as(
        "SELECT (SELECT maximum FROM payout_limit_of_one_merchant \
                 WHERE currency = $1 AND merchant_id = $2) AS own, \
                (SELECT maximum FROM payout_merchant_limit \
                 WHERE currency = $1 AND merchant_id IS NULL) AS default_of_all, \
                (SELECT largest_by_one_person FROM payout_total_limit WHERE currency = $1) \
                    AS largest_by_one_person, \
                (SELECT least(round_amount, unresolved_amount) FROM payout_total_limit \
                 WHERE currency = $1) AS smaller_total",
    )
    .bind(CURRENCY)
    .bind(merchant_id)
    .fetch_one(connection)
    .await
}

async fn lock_the_limits_and_the_merchant(
    tx: &mut PgConnection,
    merchant_id: i64,
) -> Result<(), sqlx::Error> {
    let asked = Instant::now();
    wait_at_most(tx, WAIT_OF_A_COMMAND).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-budget'), hashtext($1))")
        .bind(CURRENCY)
        .execute(&mut *tx)
        .await?;
    let left = WAIT_OF_A_COMMAND
        .saturating_sub(asked.elapsed())
        .max(Duration::from_millis(1));
    wait_at_most(tx, left).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-batch'), hashtext($1))")
        .bind(merchant_id.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(())
}

macro_rules! kept {
    () => {
        "change_number, command_key, merchant_id, currency, own_before, own_after, \
         default_then, staff, reason_code, reason, reference, changed_at"
    };
}

pub async fn change(
    database: &Database,
    change: &LimitChange<'_>,
) -> Result<LimitChanged, sqlx::Error> {
    let mut tx = begin(database).await?;
    let locked = lock_the_limits_and_the_merchant(&mut tx, change.merchant_id).await;
    if not_given(&locked) {
        return Ok(LimitChanged::NotCommitted);
    }
    locked?;
    let kept: Option<KeptChange> = sqlx::query_as(concat!(
        "SELECT ",
        kept!(),
        " FROM payout_merchant_limit_change WHERE command_key = $1"
    ))
    .bind(change.key)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(kept) = kept {
        return Ok(if kept.is_of(change) {
            LimitChanged::Kept(kept)
        } else {
            LimitChanged::OtherContent
        });
    }
    let limit = limit_of(&mut tx, change.merchant_id).await?;
    if let Err(refused) = change.asked.judged(limit.now()) {
        return Ok(LimitChanged::Refused(refused, limit));
    }
    let statement = match (limit.own, change.asked.own) {
        (_, None) => {
            "DELETE FROM payout_limit_of_one_merchant WHERE currency = $1 AND merchant_id = $2"
        }
        (None, Some(_)) => {
            "INSERT INTO payout_limit_of_one_merchant (currency, merchant_id, maximum) \
             VALUES ($1, $2, $3)"
        }
        (Some(_), Some(_)) => {
            "UPDATE payout_limit_of_one_merchant SET maximum = $3 \
             WHERE currency = $1 AND merchant_id = $2"
        }
    };
    let mut written = sqlx::query(statement)
        .bind(CURRENCY)
        .bind(change.merchant_id);
    if let Some(maximum) = change.asked.own {
        written = written.bind(maximum);
    }
    if written.execute(&mut *tx).await?.rows_affected() != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    let kept = sqlx::query_as(concat!(
        "INSERT INTO payout_merchant_limit_change \
             (command_key, merchant_id, currency, own_before, own_after, default_then, \
              staff, reason_code, reason, reference) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING ",
        kept!()
    ))
    .bind(change.key)
    .bind(change.merchant_id)
    .bind(CURRENCY)
    .bind(limit.own)
    .bind(change.asked.own)
    .bind(limit.default_now())
    .bind(&change.by.staff)
    .bind(change.by.code)
    .bind(&change.by.note)
    .bind(&change.by.reference)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(LimitChanged::Kept(kept))
}

#[derive(Debug, FromRow)]
pub struct ListedChange {
    pub id: String,
    pub by_two_logins: bool,
    pub key: String,
    pub number: i64,
    pub merchant_id: i64,
    pub currency: String,
    pub own_before: Option<i64>,
    pub own_after: Option<i64>,
    pub default_then: Option<i64>,
    pub staff: String,
    pub approved_by: Option<String>,
    pub reason_code: Option<String>,
    pub reason: String,
    pub reference: Option<String>,
    pub changed_at: OffsetDateTime,
}

pub async fn changes(
    database: &Database,
    merchant_id: Option<i64>,
    before: Option<Mark<String>>,
    most: i64,
) -> Result<Vec<ListedChange>, sqlx::Error> {
    let (since, id) = before.map(|mark| (mark.since, mark.id)).unzip();
    sqlx::query_as(
        "SELECT * FROM ( \
             SELECT 'p' || change_number AS id, false AS by_two_logins, command_key AS key, \
                    change_number AS number, merchant_id, currency, own_before, own_after, \
                    default_then, staff, NULL AS approved_by, reason_code, reason, reference, \
                    changed_at \
             FROM payout_merchant_limit_change \
             UNION ALL \
             SELECT 't' || approved.version, true, asked.request_key, approved.version, \
                    asked.merchant_id, $1, asked.previous[1], asked.limits[1], NULL, \
                    asked.requested_by, approved.approved_by, NULL, asked.reason, \
                    asked.reference, approved.approved_at \
             FROM payout_batch_limit_receipt approved \
             JOIN payout_batch_limit_request asked USING (request_key) \
             WHERE asked.scope = 'MERCHANT') changes \
         WHERE ($2::bigint IS NULL OR merchant_id = $2) \
           AND ($3::timestamptz IS NULL OR (changed_at, id COLLATE \"C\") < ($3, $4 COLLATE \"C\")) \
         ORDER BY changed_at DESC, id COLLATE \"C\" DESC LIMIT $5",
    )
    .bind(CURRENCY)
    .bind(merchant_id)
    .bind(since)
    .bind(id)
    .bind(most)
    .fetch_all(database.pool())
    .await
}
