use jaypay_common::database::Database;

use super::persistence::current_account;
use crate::domain::well_formed_request_id;

#[derive(Clone, Copy)]
pub struct Fence {
    pub incarnation: sqlx::types::Uuid,
    pub revision: i64,
    pub obligation_revision: i64,
}

impl Fence {
    pub(super) fn invalid(self) -> bool {
        self.incarnation.is_nil()
            || self.obligation_revision <= 0
            || self.obligation_revision > self.revision
    }
}

#[derive(Clone, Copy)]
pub struct Payout<'a> {
    pub payment_id: i64,
    pub merchant_id: i64,
    pub amount: i64,
    pub currency: &'a str,
    pub attempt_key: &'a str,
}

impl<'a> Payout<'a> {
    pub fn to(self, account_id: i64) -> Attempt<'a> {
        Attempt {
            payment_id: self.payment_id,
            merchant_id: self.merchant_id,
            account_id,
            amount: self.amount,
            currency: self.currency,
            attempt_key: self.attempt_key,
        }
    }
}

pub struct Attempt<'a> {
    pub payment_id: i64,
    pub merchant_id: i64,
    pub account_id: i64,
    pub amount: i64,
    pub currency: &'a str,
    pub attempt_key: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Recorded { account_id: i64 },
    Same { account_id: i64 },
    Refused,
}

pub async fn record(database: &Database, payout: &Payout<'_>) -> Result<Outcome, sqlx::Error> {
    record_fenced(database, payout, None).await
}

pub(super) async fn record_fenced(
    database: &Database,
    payout: &Payout<'_>,
    fence: Option<Fence>,
) -> Result<Outcome, sqlx::Error> {
    if fence.is_some_and(Fence::invalid)
        || payout.payment_id <= 0
        || payout.merchant_id <= 0
        || payout.amount <= 0
        || payout.currency != "KRW"
        || !well_formed_request_id(payout.attempt_key)
    {
        return Ok(Outcome::Refused);
    }

    let member = payout.merchant_id.to_string();
    let mut tx = super::persistence::lock_request(database, payout.attempt_key).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(coalesce($1, ''), 292))")
        .bind(&member)
        .execute(&mut *tx)
        .await?;
    let recorded: Option<i64> = sqlx::query_scalar(concat!(
        "INSERT INTO payout_attempt (payment_id, attempt_key, merchant_id, account_id, amount, currency, \
             control_incarnation, control_revision, obligation_revision) \
         SELECT $3, $4, $5, current.registered_bank_account_id, $6, $7, $8, $9, $10 FROM (",
        current_account!(),
        ") current WHERE NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $4) \
         ON CONFLICT DO NOTHING RETURNING account_id"
    ))
    .bind(&member)
    .bind(crate::COMPANY_BANK_ACCOUNT_NUMBER)
    .bind(payout.payment_id)
    .bind(payout.attempt_key)
    .bind(payout.merchant_id)
    .bind(payout.amount)
    .bind(payout.currency)
    .bind(fence.map(|f| f.incarnation))
    .bind(fence.map(|f| f.revision))
    .bind(fence.map(|f| f.obligation_revision))
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(account_id) = recorded {
        tx.commit().await?;
        return Ok(Outcome::Recorded { account_id });
    }

    let same: Option<i64> = sqlx::query_scalar(
        "SELECT account_id FROM payout_attempt WHERE payment_id = $1 AND attempt_key = $2 \
         AND merchant_id = $3 AND amount = $4 AND currency = $5
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $2)
           AND ($6::uuid IS NULL OR (control_incarnation = $6 AND obligation_revision = $7))",
    )
    .bind(payout.payment_id)
    .bind(payout.attempt_key)
    .bind(payout.merchant_id)
    .bind(payout.amount)
    .bind(payout.currency)
    .bind(fence.map(|f| f.incarnation))
    .bind(fence.map(|f| f.obligation_revision))
    .fetch_optional(&mut *tx)
    .await?;
    tx.rollback().await?;
    Ok(same.map_or(Outcome::Refused, |account_id| Outcome::Same { account_id }))
}
