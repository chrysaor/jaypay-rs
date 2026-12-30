use jaypay_common::database::Database;
use jaypay_id::PayoutPublicId;
use sqlx::{FromRow, PgConnection, types::Uuid};

use super::persistence::{current_account, lock_request};
use crate::{
    COMPANY_BANK_ACCOUNT_NUMBER, company_account,
    domain::{BankTransfer, CURRENCY},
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
    bank_name: Option<String>,
    bank_account_number: Option<String>,
}

macro_rules! attempts {
    () => {
        "SELECT a.batch_id, a.attempt_key, a.merchant_id, a.account_id, a.amount, a.currency, \
           a.control_incarnation, a.control_revision, b.bank_name, b.bank_account_number \
         FROM payout_batch_attempt a \
         JOIN registered_bank_account b ON b.registered_bank_account_id = a.account_id "
    };
}

impl Attempt {
    pub fn transfer(&self) -> BankTransfer {
        company_account().send(
            &self.attempt_key,
            self.bank_name.clone(),
            self.bank_account_number.clone(),
            self.amount,
        )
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

pub(super) async fn record(
    database: &Database,
    batch: &Batch,
) -> Result<Option<Attempt>, sqlx::Error> {
    let key = attempt_key(batch.batch_id);
    let member = batch.merchant_id.to_string();
    let mut tx = lock_request(database, &key).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(coalesce($1, ''), 292))")
        .bind(&member)
        .execute(&mut *tx)
        .await?;
    sqlx::query(concat!(
        "INSERT INTO payout_batch_attempt (batch_id, attempt_key, merchant_id, account_id, amount, currency, \
             control_incarnation, control_revision) \
         SELECT $3, $4, $5, current.registered_bank_account_id, $6, $7, $8, $9 FROM (",
        current_account!(),
        ") current \
         WHERE NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $4) \
           AND NOT coalesce((SELECT d.kind = 'REFUSAL' \
                                    AND before.account_id = current.registered_bank_account_id \
                             FROM payout_batch_attempt before \
                             JOIN payout_batch_delivery d USING (batch_id) \
                             WHERE before.merchant_id = $5 \
                               AND (d.kind = 'MOVEMENT' OR (d.kind = 'REFUSAL' AND d.of_the_account)) \
                             ORDER BY d.queued_at DESC, d.batch_id DESC LIMIT 1), false) \
         ON CONFLICT DO NOTHING"
    ))
    .bind(&member)
    .bind(COMPANY_BANK_ACCOUNT_NUMBER)
    .bind(batch.batch_id)
    .bind(&key)
    .bind(batch.merchant_id)
    .bind(batch.amount)
    .bind(CURRENCY)
    .bind(batch.control.incarnation)
    .bind(batch.control.revision)
    .execute(&mut *tx)
    .await?;
    let kept = sqlx::query_as(concat!(
        attempts!(),
        "WHERE a.batch_id = $1 AND a.merchant_id = $2 AND a.amount = $3 AND a.currency = $4 \
           AND a.control_incarnation = $5 \
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = a.attempt_key)"
    ))
    .bind(batch.batch_id)
    .bind(batch.merchant_id)
    .bind(batch.amount)
    .bind(CURRENCY)
    .bind(batch.control.incarnation)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(kept)
}
