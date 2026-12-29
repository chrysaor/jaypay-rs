use jaypay_business_zone::BusinessZone;
use jaypay_id::PayoutPublicId;
use sqlx::PgConnection;

use super::payout_attempt::Attempt;
use crate::{
    COMPANY_BANK_ACCOUNT_NUMBER,
    domain::{
        AccountRefusal, BankLookup, EvidenceStep, PayoutEvidence, RefusalCode, after_an_answer,
    },
};

pub(super) async fn observe_in(
    db: &mut PgConnection,
    attempt: &Attempt,
    answer: Option<&BankLookup>,
    zone: &BusinessZone,
) -> Result<(), sqlx::Error> {
    let refusal = match answer {
        Some(BankLookup::Received { decision, .. }) => {
            decision.refusal().map(|refusal| refusal.code)
        }
        _ => None,
    };
    sqlx::query(
        "INSERT INTO payout_batch_bank_evidence (batch_id, answer, refusal_code)
         SELECT $1, $2, $3
         WHERE NOT EXISTS (
             SELECT FROM (SELECT answer, refusal_code FROM payout_batch_bank_evidence
                          WHERE batch_id = $1 ORDER BY evidence_id DESC LIMIT 1) last
             WHERE last.answer = $2::text AND last.refusal_code IS NOT DISTINCT FROM $3::text)",
    )
    .bind(attempt.batch_id)
    .bind(answer.map_or("NO_ANSWER", BankLookup::name))
    .bind(refusal.map(RefusalCode::name))
    .execute(&mut *db)
    .await?;
    let outcome: Option<(String, i64)> = sqlx::query_as(
        "SELECT kind, transaction_number FROM payout_batch_delivery
         WHERE batch_id = $1 AND kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION')",
    )
    .bind(attempt.batch_id)
    .fetch_optional(&mut *db)
    .await?;
    let queued = outcome
        .as_ref()
        .and_then(|(kind, _)| PayoutEvidence::named(kind));
    match after_an_answer(queued, answer) {
        EvidenceStep::Nothing => Ok(()),
        EvidenceStep::Hold => hold(db, &attempt.attempt_key).await,
        EvidenceStep::Prove(kind) => {
            let number = proven(db, attempt.batch_id, kind, zone).await?;
            match (number, outcome) {
                (Some(number), None) => {
                    let of_the_account = (kind == PayoutEvidence::Refusal).then(|| {
                        refusal.is_some_and(|code| AccountRefusal::of_a_transfer(code).is_some())
                    });
                    queue(db, attempt.batch_id, kind, number, of_the_account).await
                }
                (Some(number), Some((_, before))) if number == before => Ok(()),
                _ => hold(db, &attempt.attempt_key).await,
            }
        }
    }
}

pub(super) async fn queue(
    db: &mut PgConnection,
    batch_id: PayoutPublicId,
    kind: PayoutEvidence,
    transaction_number: i64,
    of_the_account: Option<bool>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO payout_batch_delivery (batch_id, kind, transaction_number, of_the_account)
         VALUES ($1, $2, $3, $4) ON CONFLICT (batch_id, kind) DO NOTHING",
    )
    .bind(batch_id)
    .bind(kind.name())
    .bind(transaction_number)
    .bind(of_the_account)
    .execute(db)
    .await?;
    Ok(())
}

pub(super) async fn hold(db: &mut PgConnection, attempt_key: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO payout_batch_delivery (batch_id, kind)
         SELECT batch_id, $2 FROM payout_batch_attempt WHERE attempt_key = $1 FOR UPDATE
         ON CONFLICT (batch_id, kind) DO NOTHING",
    )
    .bind(attempt_key)
    .bind(PayoutEvidence::Hold.name())
    .execute(db)
    .await?;
    Ok(())
}

pub(super) async fn proven(
    db: &mut PgConnection,
    batch_id: PayoutPublicId,
    kind: PayoutEvidence,
    zone: &BusinessZone,
) -> Result<Option<i64>, sqlx::Error> {
    match kind {
        PayoutEvidence::Movement => movement_in(db, batch_id, zone).await,
        PayoutEvidence::Refusal => closing_in(db, batch_id, kind, "REFUSED").await,
        PayoutEvidence::Cancellation => closing_in(db, batch_id, kind, "CANCELLED").await,
        PayoutEvidence::Return => return_in(db, batch_id, zone).await,
        PayoutEvidence::Hold => Ok(None),
    }
}

async fn closing_in(
    db: &mut PgConnection,
    batch_id: PayoutPublicId,
    kind: PayoutEvidence,
    answer: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT r.transaction_number FROM payout_batch_attempt a
         JOIN registered_bank_account b ON b.registered_bank_account_id = a.account_id
         JOIN pretend_bank_received_transfer r ON r.request_id = a.attempt_key
         WHERE a.batch_id = $1
           AND b.membership_id = a.merchant_id::text AND b.bank_account_number = r.to_account
           AND r.from_account = $2 AND r.from_account <> r.to_account
           AND r.amount = a.amount AND r.transaction_number > 0
           AND NOT r.money_moved AND NOT r.pays_late
           AND (($3 = 'CANCELLED' AND r.bank_decision = 'ACCEPTED' AND r.cancelled
                 AND r.answers_cancel AND r.refusal_code IS NULL AND r.refusal_message IS NULL)
             OR ($3 = 'REFUSED' AND r.bank_decision = 'REFUSED' AND NOT r.cancelled
                 AND r.refusal_code IS NOT NULL))
           AND EXISTS (SELECT FROM payout_batch_bank_evidence WHERE batch_id = $1 AND answer = $3)
           AND NOT EXISTS (SELECT FROM payout_batch_bank_evidence WHERE batch_id = $1
                           AND answer IN ('LANDED', 'CANCELLED', 'REFUSED', 'REFUSED_BUT_MOVED')
                           AND answer <> $3)
           AND NOT EXISTS (SELECT FROM payout_batch_bank_evidence e WHERE e.batch_id = $1
                           AND e.answer IN ('NEVER_RECEIVED', 'STILL_PROCESSING')
                           AND EXISTS (SELECT FROM payout_batch_bank_evidence c WHERE c.batch_id = $1
                                       AND c.answer = $3 AND c.evidence_id < e.evidence_id))
           AND NOT EXISTS (SELECT FROM payout_batch_delivery WHERE batch_id = $1 AND kind <> $4)
           AND NOT EXISTS (SELECT FROM pretend_bank_return
                           WHERE r.transaction_number IN (original_number, return_number))
           AND NOT EXISTS (SELECT FROM pretend_bank_booking_correction
                           WHERE transaction_number = r.transaction_number)
           AND NOT EXISTS (SELECT FROM bank_transfer WHERE request_id = a.attempt_key)
           AND NOT EXISTS (SELECT FROM bank_statement_line
                           WHERE request_id = a.attempt_key OR transaction_number = r.transaction_number)",
    )
    .bind(batch_id)
    .bind(COMPANY_BANK_ACCOUNT_NUMBER)
    .bind(answer)
    .bind(kind.name())
    .fetch_optional(db)
    .await
}

async fn movement_in(
    db: &mut PgConnection,
    batch_id: PayoutPublicId,
    zone: &BusinessZone,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT r.transaction_number FROM payout_batch_attempt a
         JOIN registered_bank_account b ON b.registered_bank_account_id = a.account_id
         JOIN pretend_bank_received_transfer r ON r.request_id = a.attempt_key
         WHERE a.batch_id = $1
           AND b.membership_id = a.merchant_id::text AND b.bank_account_number = r.to_account
           AND r.from_account = $2 AND r.from_account <> r.to_account
           AND r.amount = a.amount AND r.transaction_number > 0
           AND r.bank_decision = 'ACCEPTED' AND NOT r.cancelled AND r.money_moved
           AND r.refusal_code IS NULL AND r.refusal_message IS NULL
           AND EXISTS (SELECT FROM payout_batch_bank_evidence WHERE batch_id = $1 AND answer = 'LANDED')
           AND NOT EXISTS (SELECT FROM payout_batch_bank_evidence WHERE batch_id = $1
                           AND answer IN ('CANCELLED', 'REFUSED', 'REFUSED_BUT_MOVED'))
           AND NOT EXISTS (SELECT FROM payout_batch_delivery
                           WHERE batch_id = $1 AND kind NOT IN ('MOVEMENT', 'RETURN', 'HOLD'))
           AND NOT EXISTS (SELECT FROM bank_transfer WHERE request_id = a.attempt_key)
           AND NOT EXISTS (SELECT FROM pretend_bank_return WHERE return_number = r.transaction_number)
           AND NOT EXISTS (SELECT FROM pretend_bank_booking_correction
                           WHERE transaction_number = r.transaction_number)
           AND NOT EXISTS (
               SELECT FROM bank_statement_line l JOIN bank_statement s USING (day, revision)
               WHERE (l.request_id = a.attempt_key OR l.transaction_number = r.transaction_number)
                 AND (l.request_id <> a.attempt_key OR l.transaction_number <> r.transaction_number
                      OR s.account <> r.from_account OR l.amount <> -r.amount
                      OR l.booked_at <> r.received_at OR l.day <> (r.received_at AT TIME ZONE $3)::date))
           AND NOT EXISTS (
               SELECT FROM bank_statement_in_force s
               WHERE s.day = (r.received_at AT TIME ZONE $3)::date
                 AND NOT EXISTS (SELECT FROM bank_statement_line l
                                 WHERE l.day = s.day AND l.revision = s.revision
                                   AND l.transaction_number = r.transaction_number))",
    )
    .bind(batch_id)
    .bind(COMPANY_BANK_ACCOUNT_NUMBER)
    .bind(zone.name())
    .fetch_optional(db)
    .await
}

async fn return_in(
    db: &mut PgConnection,
    batch_id: PayoutPublicId,
    zone: &BusinessZone,
) -> Result<Option<i64>, sqlx::Error> {
    let Some(original) = movement_in(db, batch_id, zone).await? else {
        return Ok(None);
    };
    sqlx::query_scalar(
        "SELECT r.transaction_number FROM pretend_bank_return link
         JOIN pretend_bank_received_transfer o ON o.transaction_number = link.original_number
         JOIN pretend_bank_received_transfer r ON r.transaction_number = link.return_number
         WHERE o.transaction_number = $1 AND r.request_id <> o.request_id
           AND r.from_account = o.to_account AND r.to_account = o.from_account
           AND r.amount = o.amount AND r.received_at >= o.received_at
           AND r.bank_decision = 'ACCEPTED' AND r.money_moved AND NOT r.cancelled
           AND r.refusal_code IS NULL AND r.refusal_message IS NULL
           AND NOT EXISTS (SELECT FROM pretend_bank_return other
                           WHERE (other.original_number = $1 AND other.return_number <> link.return_number)
                              OR other.original_number = link.return_number)
           AND NOT EXISTS (SELECT FROM payout_batch_attempt WHERE attempt_key = r.request_id)
           AND NOT EXISTS (SELECT FROM bank_transfer WHERE request_id = r.request_id)
           AND NOT EXISTS (SELECT FROM pretend_bank_booking_correction
                           WHERE transaction_number = r.transaction_number)
           AND NOT EXISTS (
               SELECT FROM bank_statement_line l JOIN bank_statement s USING (day, revision)
               WHERE (l.request_id = r.request_id OR l.transaction_number = r.transaction_number)
                 AND (l.request_id <> r.request_id OR l.transaction_number <> r.transaction_number
                      OR s.account <> r.to_account OR l.amount <> r.amount
                      OR l.booked_at <> r.received_at OR l.day <> (r.received_at AT TIME ZONE $2)::date))
           AND NOT EXISTS (
               SELECT FROM bank_statement_in_force s
               WHERE s.day = (r.received_at AT TIME ZONE $2)::date
                 AND NOT EXISTS (SELECT FROM bank_statement_line l
                                 WHERE l.day = s.day AND l.revision = s.revision
                                   AND l.transaction_number = r.transaction_number))",
    )
    .bind(original)
    .bind(zone.name())
    .fetch_optional(db)
    .await
}
