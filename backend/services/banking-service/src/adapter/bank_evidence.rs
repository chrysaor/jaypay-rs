use jaypay_common::database::Database;

use super::payout_attempt::Attempt;
use crate::domain::BankLookup;

pub async fn observe(
    database: &Database,
    attempt: &Attempt<'_>,
    answer: Option<&BankLookup>,
) -> Result<bool, sqlx::Error> {
    let refusal_code = match answer {
        Some(BankLookup::Received { decision, .. }) => {
            decision.refusal().map(|refusal| refusal.code.name())
        }
        _ => None,
    };
    let inserted = sqlx::query(
        "INSERT INTO bank_evidence (attempt_key, answer, refusal_code)
         SELECT attempt_key, $7, $8 FROM payout_attempt
         WHERE payment_id = $1 AND attempt_key = $2 AND merchant_id = $3
           AND account_id = $4 AND amount = $5 AND currency = $6
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $2)",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.merchant_id)
    .bind(attempt.account_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .bind(answer.map_or("NO_ANSWER", BankLookup::name))
    .bind(refusal_code)
    .execute(database.pool())
    .await?;
    Ok(inserted.rows_affected() == 1)
}
