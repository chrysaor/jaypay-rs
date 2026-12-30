use jaypay_common::database::Database;
use jaypay_id::PayoutPublicId;
use sqlx::{FromRow, PgConnection, Postgres, Transaction, types::Uuid};
use time::Date;

use super::persistence::lock_request;
use crate::{
    company_account,
    domain::{BankTransfer, CURRENCY, payout_account::ListedBank, refusals_of_the_account},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Control {
    pub incarnation: Uuid,
    pub revision: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct Batch {
    pub batch_id: PayoutPublicId,
    pub merchant_id: i64,
    pub payout_day: Date,
    pub amount: i64,
    pub control: Control,
}

pub fn attempt_key(batch_id: PayoutPublicId) -> String {
    format!("payout-batch-{}", batch_id.as_uuid())
}

#[derive(Clone, Debug, FromRow)]
pub(super) struct Attempt {
    pub batch_id: PayoutPublicId,
    pub attempt_key: String,
    pub merchant_id: i64,
    pub account_id: i64,
    pub amount: i64,
    pub currency: String,
    pub control_incarnation: Uuid,
    pub control_revision: i64,
    pub designation_revision: i64,
    pub payout_day: Date,
    bank_code: String,
    account_number: String,
}

macro_rules! attempts {
    () => {
        "SELECT a.batch_id, a.attempt_key, a.merchant_id, a.account_id, a.amount, a.currency, \
           a.control_incarnation, a.control_revision, a.designation_revision, a.payout_day, \
           b.bank_code, b.account_number \
         FROM payout_batch_attempt a \
         JOIN merchant_bank_account b ON b.account_id = a.account_id "
    };
}

impl Attempt {
    pub fn transfer(&self) -> BankTransfer {
        company_account().send(
            &self.attempt_key,
            ListedBank::coded(&self.bank_code).map(|bank| bank.name().to_owned()),
            Some(self.account_number.clone()),
            self.amount,
        )
    }

    pub async fn lock_with_its_merchant(
        db: &mut PgConnection,
        batch_id: PayoutPublicId,
    ) -> Result<Option<Self>, sqlx::Error> {
        let Some(merchant_id) =
            sqlx::query_scalar("SELECT merchant_id FROM payout_batch_attempt WHERE batch_id = $1")
                .bind(batch_id)
                .fetch_optional(&mut *db)
                .await?
        else {
            return Ok(None);
        };
        lock_merchant(db, merchant_id).await?;
        Self::lock(db, batch_id).await
    }

    pub async fn lock(
        db: &mut PgConnection,
        batch_id: PayoutPublicId,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as(concat!(
            attempts!(),
            "WHERE a.batch_id = $1 FOR UPDATE OF a FOR SHARE OF b"
        ))
        .bind(batch_id)
        .fetch_optional(db)
        .await
    }
}

async fn lock_merchant(db: &mut PgConnection, merchant_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 292))")
        .bind(merchant_id.to_string())
        .execute(db)
        .await
        .map(drop)
}

pub(super) async fn record(
    database: &Database,
    batch: &Batch,
) -> Result<Option<(Transaction<'static, Postgres>, Attempt)>, sqlx::Error> {
    let key = attempt_key(batch.batch_id);
    let mut tx = lock_request(database, &key).await?;
    lock_merchant(&mut tx, batch.merchant_id).await?;
    sqlx::query(
        "INSERT INTO payout_batch_attempt (batch_id, attempt_key, merchant_id, account_id, \
             designation_revision, payout_day, amount, currency, control_incarnation, control_revision) \
         SELECT $1, $2, $3, current.account_id, current.revision, $4, $5, $6, $7, $8 \
         FROM (SELECT account_id, revision FROM payout_designation \
               WHERE merchant_id = $3 ORDER BY revision DESC LIMIT 1) current \
         WHERE NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $2) \
           AND NOT EXISTS (SELECT 1 FROM payout_batch_attempt before \
                           JOIN payout_batch_bank_evidence e USING (batch_id) \
                           WHERE before.account_id = current.account_id \
                             AND e.answer = 'REFUSED' AND e.refusal_code = ANY($9)) \
         ON CONFLICT DO NOTHING",
    )
    .bind(batch.batch_id)
    .bind(&key)
    .bind(batch.merchant_id)
    .bind(batch.payout_day)
    .bind(batch.amount)
    .bind(CURRENCY)
    .bind(batch.control.incarnation)
    .bind(batch.control.revision)
    .bind(refusals_of_the_account())
    .execute(&mut *tx)
    .await?;
    let kept: Option<Attempt> = sqlx::query_as(concat!(
        attempts!(),
        "WHERE a.batch_id = $1 AND a.merchant_id = $2 AND a.amount = $3 AND a.currency = $4 \
           AND a.control_incarnation = $5 AND a.payout_day = $6 \
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = a.attempt_key)"
    ))
    .bind(batch.batch_id)
    .bind(batch.merchant_id)
    .bind(batch.amount)
    .bind(CURRENCY)
    .bind(batch.control.incarnation)
    .bind(batch.payout_day)
    .fetch_optional(&mut *tx)
    .await?;
    Ok(kept.map(|attempt| (tx, attempt)))
}
