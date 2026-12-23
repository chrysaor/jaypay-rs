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

pub struct Cancellation<'a> {
    attempt: &'a Attempt<'a>,
    transaction_number: i64,
}

impl Cancellation<'_> {
    pub fn transaction_number(&self) -> i64 {
        self.transaction_number
    }

    pub fn attempt(&self) -> &Attempt<'_> {
        self.attempt
    }
}

pub async fn prove_cancellation<'a>(
    database: &Database,
    attempt: &'a Attempt<'a>,
    company_account: &str,
) -> Result<Option<Cancellation<'a>>, sqlx::Error> {
    if company_account.trim().is_empty() {
        return Ok(None);
    }
    let number = sqlx::query_scalar(
        "SELECT r.transaction_number FROM payout_attempt a
         JOIN registered_bank_account b ON b.registered_bank_account_id = a.account_id
         JOIN pretend_bank_received_transfer r ON r.request_id = a.attempt_key
         WHERE a.payment_id = $1 AND a.attempt_key = $2 AND a.merchant_id = $3
           AND a.account_id = $4 AND a.amount = $5 AND a.currency = $6
           AND b.membership_id = a.merchant_id::text AND b.bank_account_number = r.to_account
           AND r.from_account = $7 AND r.amount = a.amount AND r.transaction_number > 0
           AND r.bank_decision = 'ACCEPTED' AND r.cancelled AND NOT r.money_moved
           AND r.answers_cancel AND NOT r.pays_late
           AND r.refusal_code IS NULL AND r.refusal_message IS NULL
           AND EXISTS (SELECT 1 FROM bank_evidence
                       WHERE attempt_key = a.attempt_key AND answer = 'CANCELLED')
           AND NOT EXISTS (SELECT 1 FROM bank_evidence WHERE attempt_key = a.attempt_key
                           AND answer IN ('LANDED', 'REFUSED_BUT_MOVED'))
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = a.attempt_key)
           AND NOT EXISTS (SELECT 1 FROM bank_statement_line
                           WHERE request_id = a.attempt_key OR transaction_number = r.transaction_number)",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.merchant_id)
    .bind(attempt.account_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .bind(company_account)
    .fetch_optional(database.pool())
    .await?;
    Ok(number.map(|transaction_number| Cancellation {
        attempt,
        transaction_number,
    }))
}

pub struct Movement<'a> {
    attempt: &'a Attempt<'a>,
    transaction_number: i64,
}

impl Movement<'_> {
    pub fn transaction_number(&self) -> i64 {
        self.transaction_number
    }

    pub fn attempt(&self) -> &Attempt<'_> {
        self.attempt
    }
}

pub async fn prove_movement<'a>(
    database: &Database,
    attempt: &'a Attempt<'a>,
    company_account: &str,
) -> Result<Option<Movement<'a>>, sqlx::Error> {
    if company_account.trim().is_empty() {
        return Ok(None);
    }
    let number = sqlx::query_scalar(
        "SELECT r.transaction_number FROM payout_attempt a
         JOIN registered_bank_account b ON b.registered_bank_account_id = a.account_id
         JOIN pretend_bank_received_transfer r ON r.request_id = a.attempt_key
         WHERE a.payment_id = $1 AND a.attempt_key = $2 AND a.merchant_id = $3
           AND a.account_id = $4 AND a.amount = $5 AND a.currency = $6
           AND b.membership_id = a.merchant_id::text AND b.bank_account_number = r.to_account
           AND r.from_account = $7 AND r.from_account <> r.to_account
           AND r.amount = a.amount AND r.transaction_number > 0
           AND r.bank_decision = 'ACCEPTED' AND NOT r.cancelled AND r.money_moved
           AND r.refusal_code IS NULL AND r.refusal_message IS NULL
           AND EXISTS (SELECT 1 FROM bank_evidence
                       WHERE attempt_key = a.attempt_key AND answer = 'LANDED')
           AND NOT EXISTS (SELECT 1 FROM bank_evidence WHERE attempt_key = a.attempt_key
                           AND answer IN ('CANCELLED', 'REFUSED', 'REFUSED_BUT_MOVED'))
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = a.attempt_key)
           AND NOT EXISTS (SELECT 1 FROM pretend_bank_booking_correction
                           WHERE transaction_number = r.transaction_number)
           AND NOT EXISTS (
               SELECT 1 FROM bank_statement_line l JOIN bank_statement s USING (day, revision)
               WHERE (l.request_id = a.attempt_key OR l.transaction_number = r.transaction_number)
                 AND (l.request_id <> a.attempt_key OR l.transaction_number <> r.transaction_number
                      OR s.account <> r.from_account OR l.amount <> -r.amount
                      OR l.booked_at <> r.received_at OR l.day <> (r.received_at AT TIME ZONE $8)::date))
           AND NOT EXISTS (
               SELECT 1 FROM bank_statement_in_force s
               WHERE s.day = (r.received_at AT TIME ZONE $8)::date
                 AND NOT EXISTS (SELECT 1 FROM bank_statement_line l
                                 WHERE l.day = s.day AND l.revision = s.revision
                                   AND l.transaction_number = r.transaction_number))",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.merchant_id)
    .bind(attempt.account_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .bind(company_account)
    .bind(super::bank::BUSINESS_DAY_ZONE)
    .fetch_optional(database.pool())
    .await?;
    Ok(number.map(|transaction_number| Movement {
        attempt,
        transaction_number,
    }))
}
