use jaypay_common::database::Database;

use super::{
    ConfirmedMovement, Prepared, commit_movement, commit_return, confirmed_movement, eligible,
    lock_budget,
};
use crate::{
    adapter::payout_control::lock_obligation,
    domain::{Entry, PayoutObligation},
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
    let reserved: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM payout_obligation p JOIN payout_reservation r USING (payment_id)
            WHERE r.payment_id = $1 AND r.attempt_key = $2 AND r.merchant_id = $3
              AND r.account_id = $4 AND r.sent = $5 AND r.currency = $6
              AND p.entry_key = $7 AND p.provenance = 'LIVE'
              AND p.merchant_id = r.merchant_id AND p.sent = r.sent AND p.currency = r.currency
              AND p.control_incarnation = r.incarnation
              AND p.control_revision BETWEEN 1 AND r.control_revision)",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.merchant_id)
    .bind(attempt.account_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .bind(entry_key)
    .fetch_one(&mut *tx)
    .await?;
    if !reserved {
        return Ok(false);
    }
    super::keep_hold(
        tx,
        attempt.payment_id,
        attempt.attempt_key,
        attempt.account_id,
        true,
    )
    .await
}
