use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection, Postgres, Transaction};

use super::{
    ConfirmedMovement, Prepared, commit_movement, commit_return, confirmed_movement, eligible,
    lock_budget,
};
use crate::{
    adapter::payout_control::{Control, lock_obligation},
    domain::{Entry, PayoutClosing, PayoutObligation},
};

pub(in crate::adapter) async fn record_movement(
    database: &Database,
    movement: &ConfirmedMovement,
    return_number: Option<i64>,
) -> Result<bool, sqlx::Error> {
    let mut tx = lock_budget(database).await?;
    let payment_id = movement.payment_id.to_string();
    let entry_key = Entry::payout_key(&payment_id);
    lock_obligation(&mut tx, &entry_key).await?;
    let confirmation = format!("confirmed:{entry_key}");
    if return_number.is_none()
        && let Some(prior) = confirmed_movement(&mut tx, &confirmation).await?
    {
        return Ok(&prior == movement);
    }
    let Some((debit_request_id, merchant_id, owed, offset, incarnation, control_revision)) =
        sqlx::query_as::<_, (String, String, i64, i64, uuid::Uuid, i64)>(
            "SELECT debit_request_id, merchant_id::text, owed, offset_kept, control_incarnation, control_revision
             FROM payout_obligation WHERE payment_id = $1 AND entry_key = $2
               AND provenance = 'LIVE' AND control_revision > 0",
        )
        .bind(movement.payment_id)
        .bind(&entry_key)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(false);
    };
    let binding = PayoutObligation {
        payment_id,
        debit_request_id,
        merchant_id,
        owed,
        offset,
        entry_key,
        control_incarnation: Some(incarnation),
        control_revision: Some(control_revision),
        in_batch_input: false,
    };
    let attempt = Prepared {
        payment_id: movement.payment_id,
        merchant_id: movement.merchant_id,
        account_id: movement.account_id,
        amount: movement.amount,
        currency: &movement.currency,
        attempt_key: &movement.attempt_key,
    };
    if !eligible(
        &mut tx,
        &binding,
        &attempt,
        return_number.unwrap_or(movement.transaction_number),
        return_number.map(|_| movement.transaction_number),
    )
    .await?
    {
        if reservation(&mut tx, &attempt, &binding.entry_key)
            .await?
            .is_some_and(|r| r.cancelled_number.is_some())
        {
            hold_reservation(tx, &attempt).await?;
        }
        return Ok(false);
    }
    if let Some(number) = return_number {
        return Ok(
            commit_return(tx, &binding, movement.payment_id, movement.amount, number)
                .await?
                .is_some(),
        );
    }
    commit_movement(
        tx,
        &binding,
        movement.payment_id,
        movement.amount,
        movement.transaction_number,
    )
    .await
}

pub(in crate::adapter) async fn record_evidence_hold(
    database: &Database,
    attempt: &Prepared<'_>,
) -> Result<bool, sqlx::Error> {
    let mut tx = lock_budget(database).await?;
    let entry_key = Entry::payout_key(&attempt.payment_id.to_string());
    lock_obligation(&mut tx, &entry_key).await?;
    if reservation(&mut tx, attempt, &entry_key).await?.is_none() {
        return Ok(false);
    }
    hold_reservation(tx, attempt).await
}

#[derive(FromRow)]
struct Reserved {
    incarnation: uuid::Uuid,
    control_revision: i64,
    obligation_revision: i64,
    cancelled_number: Option<i64>,
    verified_control_revision: Option<i64>,
    closed_as: Option<String>,
}

async fn reservation(
    db: &mut PgConnection,
    attempt: &Prepared<'_>,
    entry_key: &str,
) -> Result<Option<Reserved>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.incarnation, r.control_revision, p.control_revision AS obligation_revision,
                c.transaction_number AS cancelled_number, c.verified_control_revision,
                c.outcome AS closed_as
            FROM payout_obligation p JOIN payout_reservation r USING (payment_id)
            LEFT JOIN payout_cancellation c USING (payment_id)
            WHERE r.payment_id = $1 AND r.attempt_key = $2 AND r.merchant_id = $3
              AND r.account_id = $4 AND r.sent = $5 AND r.currency = $6
              AND p.entry_key = $7 AND p.provenance = 'LIVE'
              AND p.merchant_id = r.merchant_id AND p.sent = r.sent AND p.currency = r.currency
              AND p.control_incarnation = r.incarnation
              AND p.control_revision BETWEEN 1 AND r.control_revision",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.merchant_id)
    .bind(attempt.account_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .bind(entry_key)
    .fetch_optional(db)
    .await
}

async fn hold_reservation(
    tx: Transaction<'_, Postgres>,
    attempt: &Prepared<'_>,
) -> Result<bool, sqlx::Error> {
    super::keep_hold(
        tx,
        attempt.payment_id,
        attempt.attempt_key,
        attempt.account_id,
        true,
    )
    .await
}

pub(in crate::adapter) async fn record_cancellation(
    database: &Database,
    seen: Control,
    obligation_revision: i64,
    attempt: &Prepared<'_>,
    transaction_number: i64,
    closing: PayoutClosing,
) -> Result<bool, sqlx::Error> {
    let mut tx = lock_budget(database).await?;
    let entry_key = Entry::payout_key(&attempt.payment_id.to_string());
    lock_obligation(&mut tx, &entry_key).await?;
    let Some(reserved) = reservation(&mut tx, attempt, &entry_key).await? else {
        return Ok(false);
    };
    if reserved.incarnation != seen.incarnation
        || reserved.control_revision != seen.revision
        || reserved.obligation_revision != obligation_revision
    {
        return Ok(false);
    }
    let (moved, conflict): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM payout_movement WHERE payment_id = $1)
             OR EXISTS (SELECT 1 FROM ledger_entry WHERE entry_key = 'confirmed:' || $2)
             OR EXISTS (SELECT 1 FROM ledger_command WHERE scope = 'PAYOUT_CONFIRMATION'
                        AND business_id = $1::bigint::text),
                EXISTS (SELECT 1 FROM payout_evidence_hold WHERE payment_id = $1 OR attempt_key = $3)
             OR EXISTS (SELECT 1 FROM payout_movement WHERE transaction_number = $4)
             OR EXISTS (SELECT 1 FROM payout_return WHERE return_number = $4)",
    )
    .bind(attempt.payment_id)
    .bind(entry_key)
    .bind(attempt.attempt_key)
    .bind(transaction_number)
    .fetch_one(&mut *tx)
    .await?;
    if moved {
        hold_reservation(tx, attempt).await?;
        return Ok(false);
    }
    if conflict {
        return Ok(false);
    }
    if let Some(prior) = reserved.cancelled_number {
        return Ok(prior == transaction_number
            && reserved.verified_control_revision == Some(seen.revision)
            && reserved.closed_as.as_deref() == Some(closing.name()));
    }
    super::commit_cancellation(tx, attempt.payment_id, transaction_number, closing).await
}
