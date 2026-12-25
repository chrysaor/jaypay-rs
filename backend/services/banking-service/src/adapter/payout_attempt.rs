use jaypay_common::database::Database;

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
    Recorded,
    InquireOnly,
    Refused,
}

pub async fn record(database: &Database, attempt: &Attempt<'_>) -> Result<Outcome, sqlx::Error> {
    record_fenced(database, attempt, None).await
}

pub(super) async fn record_fenced(
    database: &Database,
    attempt: &Attempt<'_>,
    fence: Option<Fence>,
) -> Result<Outcome, sqlx::Error> {
    if fence.is_some_and(Fence::invalid)
        || attempt.payment_id <= 0
        || attempt.merchant_id <= 0
        || attempt.account_id <= 0
        || attempt.amount <= 0
        || attempt.currency != "KRW"
        || !well_formed_request_id(attempt.attempt_key)
    {
        return Ok(Outcome::Refused);
    }

    let member = attempt.merchant_id.to_string();
    let mut tx = super::persistence::lock_request(database, attempt.attempt_key).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(coalesce($1, ''), 292))")
        .bind(&member)
        .execute(&mut *tx)
        .await?;
    let inserted = sqlx::query(
        "INSERT INTO payout_attempt (payment_id, attempt_key, merchant_id, account_id, amount, currency, \
             control_incarnation, control_revision, obligation_revision) \
         SELECT $1, $2, $3, $4, $5, $6, $8, $9, $10 FROM ( \
             SELECT registered_bank_account_id, linked_status_is_valid, bank_name, bank_account_number \
             FROM registered_bank_account WHERE membership_id = $7 \
             ORDER BY registered_bank_account_id DESC LIMIT 1 \
         ) latest WHERE registered_bank_account_id = $4 AND linked_status_is_valid AND bank_account_number <> $11 \
           AND bank_name ~ '[^[:space:]]' AND bank_account_number ~ '[^[:space:]]' \
           AND registered_bank_account_id = (SELECT account_after FROM bank_account_change \
               WHERE membership_id = $7 ORDER BY change_id DESC LIMIT 1) \
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $2) \
         ON CONFLICT DO NOTHING",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.merchant_id)
    .bind(attempt.account_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .bind(&member)
    .bind(fence.map(|f| f.incarnation))
    .bind(fence.map(|f| f.revision))
    .bind(fence.map(|f| f.obligation_revision))
    .bind(crate::COMPANY_BANK_ACCOUNT_NUMBER)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 1 {
        tx.commit().await?;
        return Ok(Outcome::Recorded);
    }

    let same: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM payout_attempt WHERE payment_id = $1 AND attempt_key = $2 \
         AND merchant_id = $3 AND account_id = $4 AND amount = $5 AND currency = $6
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $2)
           AND ($7::uuid IS NULL OR (control_incarnation = $7 AND control_revision = $8 AND obligation_revision = $9)))",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.merchant_id)
    .bind(attempt.account_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .bind(fence.map(|f| f.incarnation))
    .bind(fence.map(|f| f.revision))
    .bind(fence.map(|f| f.obligation_revision))
    .fetch_one(&mut *tx)
    .await?;
    tx.rollback().await?;
    Ok(if same {
        Outcome::InquireOnly
    } else {
        Outcome::Refused
    })
}

pub async fn recover_with<T>(
    database: &Database,
    attempt: &Attempt<'_>,
    request: impl AsyncFnOnce(Attempt<'_>) -> Result<T, sqlx::Error>,
) -> Result<Option<T>, sqlx::Error> {
    recover_fenced(database, attempt, None, request).await
}

pub(super) async fn recover_fenced<T>(
    database: &Database,
    attempt: &Attempt<'_>,
    fence: Option<Fence>,
    request: impl AsyncFnOnce(Attempt<'_>) -> Result<T, sqlx::Error>,
) -> Result<Option<T>, sqlx::Error> {
    if fence.is_some_and(Fence::invalid) || !well_formed_request_id(attempt.attempt_key) {
        return Ok(None);
    }
    let stored: Option<(i64, i64, i64, i64, String, String)> = sqlx::query_as(
        "SELECT payment_id, merchant_id, account_id, amount, currency, attempt_key
         FROM payout_attempt
         WHERE payment_id = $1 AND attempt_key = $2 AND merchant_id = $3
           AND account_id = $4 AND amount = $5 AND currency = $6
           AND ($7::uuid IS NULL OR (control_incarnation = $7 AND control_revision = $8 AND obligation_revision = $9))
           AND NOT EXISTS (SELECT 1 FROM payout_evidence_case WHERE attempt_key = $2)
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $2)",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.merchant_id)
    .bind(attempt.account_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .bind(fence.map(|f| f.incarnation))
    .bind(fence.map(|f| f.revision))
    .bind(fence.map(|f| f.obligation_revision))
    .fetch_optional(database.pool())
    .await?;
    let Some((payment_id, merchant_id, account_id, amount, currency, attempt_key)) = stored else {
        return Ok(None);
    };
    request(Attempt {
        payment_id,
        merchant_id,
        account_id,
        amount,
        currency: &currency,
        attempt_key: &attempt_key,
    })
    .await
    .map(Some)
}
