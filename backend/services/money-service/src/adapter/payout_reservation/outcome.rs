use super::{ConfirmedMovement, confirmed_movement};
use crate::domain::{Entry, PayoutClosing};
use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

pub(in crate::adapter) struct PayoutOutcome {
    pub movement: ConfirmedMovement,
    pub control_incarnation: Uuid,
    pub obligation_revision: i64,
    pub return_number: Option<i64>,
    pub closed_as: Option<PayoutClosing>,
}

#[derive(FromRow)]
struct Closed {
    #[sqlx(flatten)]
    movement: ConfirmedMovement,
    outcome: String,
}

pub(in crate::adapter) async fn payout_outcome(
    database: &Database,
    payment_id: i64,
) -> Result<Option<PayoutOutcome>, sqlx::Error> {
    let mut tx = database
        .pool()
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await?;
    let entry_key = Entry::payout_key(&payment_id.to_string());
    let confirmation = format!("confirmed:{entry_key}");
    let reversal = format!("returned:{entry_key}");
    let Some((control_incarnation, obligation_revision, return_number)) =
        sqlx::query_as::<_, (Uuid, i64, Option<i64>)>(
            "SELECT p.control_incarnation, p.control_revision, t.return_number
             FROM payout_obligation p LEFT JOIN payout_return t USING (payment_id)
             WHERE p.payment_id = $1 AND p.entry_key = $2 AND p.provenance = 'LIVE'
               AND p.control_incarnation <> $3
               AND (t.return_number IS NOT NULL) = EXISTS (
                   SELECT 1 FROM ledger_entry WHERE entry_key = $4)
               AND NOT EXISTS (SELECT 1 FROM ledger_line WHERE entry_key IN ($4, $5)
                               AND currency <> p.currency)",
        )
        .bind(payment_id)
        .bind(&entry_key)
        .bind(Uuid::nil())
        .bind(&reversal)
        .bind(&confirmation)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(None);
    };
    let settled = if return_number.is_some() {
        returned_movement(&mut tx, payment_id, &confirmation, &reversal).await?
    } else {
        confirmed_movement(&mut tx, &confirmation).await?
    };
    let outcome = match settled {
        Some(movement) => Some((movement, None)),
        None if return_number.is_none() => {
            closed_without_a_movement(&mut tx, payment_id, &confirmation, &reversal)
                .await?
                .and_then(|closed| {
                    PayoutClosing::named(&closed.outcome)
                        .map(|closing| (closed.movement, Some(closing)))
                })
        }
        None => None,
    };
    tx.commit().await?;
    Ok(outcome.map(|(movement, closed_as)| PayoutOutcome {
        movement,
        control_incarnation,
        obligation_revision,
        return_number,
        closed_as,
    }))
}

async fn closed_without_a_movement(
    db: &mut PgConnection,
    payment_id: i64,
    confirmation: &str,
    reversal: &str,
) -> Result<Option<Closed>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.payment_id, r.merchant_id, r.account_id, r.attempt_key,
                r.sent AS amount, r.currency, c.transaction_number, c.outcome
         FROM payout_obligation p
         JOIN payout_reservation r USING (payment_id)
         JOIN payout_cancellation c USING (payment_id)
         WHERE p.payment_id = $1 AND p.control_incarnation = r.incarnation
           AND p.control_revision BETWEEN 1 AND r.control_revision
           AND p.merchant_id = r.merchant_id AND r.merchant_id > 0 AND r.account_id > 0
           AND p.sent = r.sent AND p.currency = r.currency
           AND c.verified_control_revision = r.control_revision
           AND NOT EXISTS (SELECT 1 FROM payout_evidence_hold
                           WHERE payment_id = r.payment_id OR attempt_key = r.attempt_key)
           AND NOT EXISTS (SELECT 1 FROM payout_movement WHERE payment_id = r.payment_id
                           OR transaction_number = c.transaction_number)
           AND NOT EXISTS (SELECT 1 FROM payout_return WHERE payment_id = r.payment_id
                           OR return_number = c.transaction_number)
           AND NOT EXISTS (SELECT 1 FROM ledger_entry WHERE entry_key IN ($2, $3))
           AND NOT EXISTS (SELECT 1 FROM ledger_command WHERE scope = 'PAYOUT_CONFIRMATION'
                           AND business_id = p.payment_id::text)",
    )
    .bind(payment_id)
    .bind(confirmation)
    .bind(reversal)
    .fetch_optional(db)
    .await
}

async fn returned_movement(
    db: &mut PgConnection,
    payment_id: i64,
    confirmation: &str,
    reversal: &str,
) -> Result<Option<ConfirmedMovement>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.payment_id, r.merchant_id, r.account_id, r.attempt_key,
                r.sent AS amount, r.currency, m.transaction_number
         FROM payout_obligation p
         JOIN payout_reservation r USING (payment_id)
         JOIN payout_movement m USING (payment_id)
         JOIN payout_return t USING (payment_id)
         JOIN ledger_command c ON c.scope = 'PAYOUT_CONFIRMATION' AND c.business_id = p.payment_id::text
         WHERE p.payment_id = $1 AND p.control_incarnation = r.incarnation
           AND p.control_revision BETWEEN 1 AND r.control_revision
           AND p.merchant_id = r.merchant_id AND r.merchant_id > 0 AND r.account_id > 0
           AND p.sent = r.sent AND p.currency = r.currency
           AND c.operation = 'PAYOUT_CONFIRMATION' AND c.caller = 'banking-service'
           AND c.result = 'CONFIRMED' AND c.entry_keys = ARRAY[$2]::text[]
           AND NOT EXISTS (SELECT 1 FROM payout_evidence_hold
                           WHERE payment_id = r.payment_id OR attempt_key = r.attempt_key)
           AND NOT EXISTS (SELECT 1 FROM payout_cancellation WHERE payment_id = r.payment_id
                           OR transaction_number IN (m.transaction_number, t.return_number))
           AND NOT EXISTS (SELECT 1 FROM payout_movement WHERE transaction_number = t.return_number)
           AND NOT EXISTS (SELECT 1 FROM payout_return WHERE return_number = m.transaction_number)
           AND (SELECT count(*) FROM ledger_line WHERE entry_key IN ($2, $3)) = 4
           AND (SELECT count(DISTINCT expected.entry_key)
                FROM (VALUES ($2, r.sent), ($3, -r.sent)) AS expected(entry_key, amount)
                JOIN ledger_line bank USING (entry_key)
                JOIN ledger_line clearing USING (entry_key)
                WHERE bank.account_type = 'BANK' AND bank.account_owner = ''
                  AND bank.amount = -expected.amount
                  AND clearing.account_type = 'BANK_TRANSFER_CLEARING'
                  AND clearing.account_owner = p.entry_key AND clearing.amount = expected.amount) = 2",
    )
    .bind(payment_id)
    .bind(confirmation)
    .bind(reversal)
    .fetch_optional(db)
    .await
}
