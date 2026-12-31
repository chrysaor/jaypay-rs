use axum::http::HeaderMap;
use jaypay_common::{database::Database, service_identity::Verifier};
use sqlx::{FromRow, PgConnection, Postgres, Transaction};

mod closure;
mod outcome;
mod receipt;
pub use closure::{
    ClosedUnderTheStop, Closing, SingleGrantClosure, SingleGrantClosureRead, close_single_grants,
    close_single_grants_under_the_stop, single_grant_closure,
};
pub(super) use outcome::payout_outcome;
pub(super) use receipt::{record_cancellation, record_evidence_hold, record_movement};

use super::payout_control::{Control, DispatchEvidence, WAIT_OF_A_PAYOUT, inspect_dispatch};
use crate::domain::{
    CURRENCY, PayoutClosing, PayoutObligation, PayoutRecordedWhen,
    payout_budget::{Bucket, Scope, Totals, Usage, propose},
    well_formed_request_id,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reservation {
    Recorded,
    StillOpen { control_revision: i64 },
    InquireOnly,
    Refused,
}

pub struct Prepared<'a> {
    pub payment_id: i64,
    pub merchant_id: i64,
    pub account_id: i64,
    pub amount: i64,
    pub currency: &'a str,
    pub attempt_key: &'a str,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Grant {
    GrantedNow,
    GrantedAgain { control_revision: i64 },
    InquireOnly,
    Refused,
}

pub async fn grant(
    database: &Database,
    seen: Control,
    binding: &PayoutObligation,
    prepared: &Prepared<'_>,
    verifier: &Verifier,
    headers: &HeaderMap,
) -> Result<Grant, sqlx::Error> {
    if !verifier
        .verified_peer(headers, "money-service", "banking-service")
        .await
    {
        return Ok(Grant::Refused);
    }
    grant_verified(database, seen, binding, prepared).await
}

pub(super) async fn request_dispatch(
    database: &Database,
    seen: Control,
    obligation_revision: i64,
    prepared: &Prepared<'_>,
) -> Result<Grant, sqlx::Error> {
    let payment_id = prepared.payment_id.to_string();
    let entry_key = crate::domain::Entry::payout_key(&payment_id);
    let Some((debit_request_id, owed, offset)) = sqlx::query_as::<_, (String, i64, i64)>(
        "SELECT debit_request_id, owed, offset_kept FROM payout_obligation
         WHERE payment_id = $1 AND entry_key = $2 AND merchant_id = $3
           AND control_incarnation = $4 AND control_revision = $5 AND provenance = 'LIVE'
           AND currency = $6 AND sent = $7
           AND NOT EXISTS (SELECT 1 FROM payout_batch_input listed
                           WHERE listed.payment_id = payout_obligation.payment_id)",
    )
    .bind(prepared.payment_id)
    .bind(&entry_key)
    .bind(prepared.merchant_id)
    .bind(seen.incarnation)
    .bind(obligation_revision)
    .bind(prepared.currency)
    .bind(prepared.amount)
    .fetch_optional(database.pool())
    .await?
    else {
        return Ok(Grant::Refused);
    };
    let binding = PayoutObligation {
        payment_id,
        entry_key,
        debit_request_id,
        owed,
        offset,
        merchant_id: prepared.merchant_id.to_string(),
        control_incarnation: Some(seen.incarnation),
        control_revision: Some(obligation_revision),
        in_batch_input: false,
    };
    grant_verified(database, seen, &binding, prepared).await
}

async fn grant_verified(
    database: &Database,
    seen: Control,
    binding: &PayoutObligation,
    prepared: &Prepared<'_>,
) -> Result<Grant, sqlx::Error> {
    if prepared.payment_id <= 0
        || prepared.merchant_id <= 0
        || prepared.account_id <= 0
        || prepared.amount <= 0
        || prepared.currency != CURRENCY
        || binding
            .control_revision
            .is_none_or(|revision| revision <= 0)
        || binding.payment_id != prepared.payment_id.to_string()
        || binding.merchant_id != prepared.merchant_id.to_string()
        || binding.owed.checked_sub(binding.offset) != Some(prepared.amount)
    {
        return Ok(Grant::Refused);
    }
    let result = reserve_for(
        database,
        seen,
        binding,
        prepared.attempt_key,
        Some(prepared.account_id),
    )
    .await?;
    Ok(match result {
        Reservation::Recorded => Grant::GrantedNow,
        Reservation::StillOpen { control_revision } => Grant::GrantedAgain { control_revision },
        Reservation::InquireOnly => Grant::InquireOnly,
        Reservation::Refused => Grant::Refused,
    })
}

#[cfg(feature = "failpoints")]
pub async fn reserve(
    database: &Database,
    seen: Control,
    binding: &PayoutObligation,
    attempt: &str,
) -> Result<Reservation, sqlx::Error> {
    reserve_for(database, seen, binding, attempt, None).await
}

async fn reserve_for(
    database: &Database,
    seen: Control,
    binding: &PayoutObligation,
    attempt: &str,
    account_id: Option<i64>,
) -> Result<Reservation, sqlx::Error> {
    if !well_formed_request_id(attempt) {
        return Ok(Reservation::Refused);
    }
    let mut tx = lock_budget(database).await?;
    let closed = closure::closed(&mut tx).await?;
    let result = record(&mut tx, seen, binding, attempt, account_id, closed).await?;
    if result == Reservation::Recorded {
        tx.commit().await?;
    } else if closed && result == Reservation::Refused {
        tx.rollback().await?;
        closure::refused(database, attempt).await?;
    } else {
        tx.rollback().await?;
    }
    Ok(result)
}

async fn lock_budget(database: &Database) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = database.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT set_config('lock_timeout', $1, true)")
        .bind(format!("{}ms", WAIT_OF_A_PAYOUT.as_millis()))
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-budget'), hashtext($1))")
        .bind(CURRENCY)
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

#[cfg(feature = "failpoints")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HoldResult {
    Held,
    PriorGrant,
    Refused,
}

#[cfg(feature = "failpoints")]
pub async fn apply_evidence_hold(
    database: &Database,
    binding: &PayoutObligation,
    attempt: &Prepared<'_>,
    verifier: &Verifier,
    headers: &HeaderMap,
) -> Result<HoldResult, sqlx::Error> {
    if binding.payment_id != attempt.payment_id.to_string()
        || binding.merchant_id != attempt.merchant_id.to_string()
        || binding.owed.checked_sub(binding.offset) != Some(attempt.amount)
        || !verifier
            .verified_peer(headers, "money-service", "banking-service")
            .await
    {
        return Ok(HoldResult::Refused);
    }
    let mut tx = lock_budget(database).await?;
    super::payout_control::lock_obligation(&mut tx, &binding.entry_key).await?;
    let prior: Option<bool> = sqlx::query_scalar(
        "SELECT r.payment_id IS NOT NULL FROM payout_obligation p
         LEFT JOIN payout_reservation r USING (payment_id)
         WHERE p.payment_id = $1 AND p.merchant_id = $4 AND p.sent = $5 AND p.currency = $6
           AND p.debit_request_id = $7 AND p.entry_key = $8 AND p.owed = $9 AND p.offset_kept = $10
           AND p.provenance = 'LIVE' AND p.control_revision = $11 AND p.control_revision > 0
           AND NOT EXISTS (SELECT 1 FROM payout_reservation
                           WHERE attempt_key = $2 AND payment_id <> p.payment_id)
           AND ((r.payment_id IS NULL AND NOT EXISTS (
                    SELECT 1 FROM ledger_entry WHERE entry_key = 'confirmed:' || p.entry_key)) OR
                (r.attempt_key = $2 AND r.account_id = $3 AND r.merchant_id = p.merchant_id
                 AND r.sent = p.sent AND r.currency = p.currency AND r.incarnation = p.control_incarnation
                 AND r.control_revision >= p.control_revision))",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.account_id)
    .bind(attempt.merchant_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .bind(&binding.debit_request_id)
    .bind(&binding.entry_key)
    .bind(binding.owed)
    .bind(binding.offset)
    .bind(binding.control_revision)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(prior) = prior else {
        return Ok(HoldResult::Refused);
    };
    if !keep_hold(
        tx,
        attempt.payment_id,
        attempt.attempt_key,
        attempt.account_id,
        prior,
    )
    .await?
    {
        return Ok(HoldResult::Refused);
    }
    Ok(if prior {
        HoldResult::PriorGrant
    } else {
        HoldResult::Held
    })
}

async fn keep_hold(
    mut tx: Transaction<'_, Postgres>,
    payment_id: i64,
    attempt_key: &str,
    account_id: i64,
    prior: bool,
) -> Result<bool, sqlx::Error> {
    sqlx::query(
        "INSERT INTO payout_evidence_hold (payment_id, attempt_key, account_id, prior_grant)
         VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
    )
    .bind(payment_id)
    .bind(attempt_key)
    .bind(account_id)
    .bind(prior)
    .execute(&mut *tx)
    .await?;
    let same: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM payout_evidence_hold
         WHERE payment_id = $1 AND attempt_key = $2 AND account_id = $3 AND prior_grant = $4)",
    )
    .bind(payment_id)
    .bind(attempt_key)
    .bind(account_id)
    .bind(prior)
    .fetch_one(&mut *tx)
    .await?;
    if same {
        tx.commit().await?;
    }
    Ok(same)
}

#[cfg(feature = "failpoints")]
pub async fn release_cancelled(
    database: &Database,
    binding: &PayoutObligation,
    attempt: &Prepared<'_>,
    transaction_number: i64,
    verifier: &Verifier,
    headers: &HeaderMap,
) -> Result<bool, sqlx::Error> {
    let Some(tx) = resolution(
        database,
        binding,
        attempt,
        transaction_number,
        None,
        verifier,
        headers,
    )
    .await?
    else {
        return Ok(false);
    };
    commit_cancellation(
        tx,
        attempt.payment_id,
        transaction_number,
        PayoutClosing::Cancelled,
    )
    .await
}

async fn commit_cancellation(
    mut tx: Transaction<'_, Postgres>,
    payment_id: i64,
    transaction_number: i64,
    closing: PayoutClosing,
) -> Result<bool, sqlx::Error> {
    let inserted = sqlx::query(
        "INSERT INTO payout_cancellation
             (payment_id, transaction_number, verified_control_revision, outcome)
         SELECT payment_id, $2, control_revision, $3 FROM payout_reservation WHERE payment_id = $1
         ON CONFLICT DO NOTHING",
    )
    .bind(payment_id)
    .bind(transaction_number)
    .bind(closing.name())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(inserted.rows_affected() == 1)
}

#[derive(FromRow, PartialEq, Eq)]
pub struct ConfirmedMovement {
    pub payment_id: i64,
    pub merchant_id: i64,
    pub account_id: i64,
    pub attempt_key: String,
    pub amount: i64,
    pub currency: String,
    pub transaction_number: i64,
}

pub async fn confirmed_movement(
    db: &mut PgConnection,
    confirmation_entry_key: &str,
) -> Result<Option<ConfirmedMovement>, sqlx::Error> {
    let Some(payout_key) = confirmation_entry_key.strip_prefix("confirmed:") else {
        return Ok(None);
    };
    let Some(payment_id) = crate::domain::Entry::payment_of_the_payout(payout_key) else {
        return Ok(None);
    };
    sqlx::query_as(
        "SELECT r.payment_id, r.merchant_id, r.account_id, r.attempt_key,
                r.sent AS amount, r.currency, m.transaction_number
         FROM payout_obligation p
         JOIN payout_reservation r USING (payment_id)
         JOIN payout_movement m USING (payment_id)
         JOIN ledger_command c ON c.scope = 'PAYOUT_CONFIRMATION' AND c.business_id = $1
         WHERE p.entry_key = $2 AND p.payment_id::text = $1 AND p.payment_id > 0
           AND p.provenance = 'LIVE' AND p.control_incarnation = r.incarnation
           AND p.control_revision BETWEEN 1 AND r.control_revision
           AND p.merchant_id = r.merchant_id AND r.merchant_id > 0 AND r.account_id > 0
           AND p.sent = r.sent AND p.currency = r.currency
           AND c.operation = 'PAYOUT_CONFIRMATION' AND c.caller = 'banking-service'
           AND c.result = 'CONFIRMED' AND c.entry_keys = ARRAY[$3]::text[]
           AND (SELECT count(*) FROM ledger_line WHERE entry_key = $3) = 2
           AND EXISTS (SELECT 1 FROM ledger_line WHERE entry_key = $3
                       AND account_type = 'BANK' AND account_owner = '' AND amount = -r.sent)
           AND EXISTS (SELECT 1 FROM ledger_line WHERE entry_key = $3
                       AND account_type = 'BANK_TRANSFER_CLEARING' AND account_owner = p.entry_key
                       AND amount = r.sent)
           AND NOT EXISTS (SELECT 1 FROM payout_evidence_hold
                           WHERE payment_id = r.payment_id OR attempt_key = r.attempt_key)
           AND NOT EXISTS (SELECT 1 FROM payout_return
                           WHERE payment_id = r.payment_id OR return_number = m.transaction_number)
           AND NOT EXISTS (SELECT 1 FROM payout_cancellation
                           WHERE payment_id = r.payment_id OR transaction_number = m.transaction_number)",
    )
    .bind(payment_id)
    .bind(payout_key)
    .bind(confirmation_entry_key)
    .fetch_optional(db)
    .await
}

#[cfg(feature = "failpoints")]
pub async fn confirm_movement(
    database: &Database,
    binding: &PayoutObligation,
    attempt: &Prepared<'_>,
    transaction_number: i64,
    verifier: &Verifier,
    headers: &HeaderMap,
) -> Result<bool, sqlx::Error> {
    let Some(tx) = resolution(
        database,
        binding,
        attempt,
        transaction_number,
        None,
        verifier,
        headers,
    )
    .await?
    else {
        return Ok(false);
    };
    commit_movement(
        tx,
        binding,
        attempt.payment_id,
        attempt.amount,
        transaction_number,
    )
    .await
}

async fn commit_movement(
    mut tx: Transaction<'_, Postgres>,
    binding: &PayoutObligation,
    payment_id: i64,
    amount: i64,
    transaction_number: i64,
) -> Result<bool, sqlx::Error> {
    use crate::{
        application::{Books, posting},
        domain::Entry,
        ledger::{Command, Scope},
    };
    let failed = |_| sqlx::Error::Protocol("Could not record the payout confirmation".into());
    let Some(payout) = tx.find_entry(&binding.entry_key).await.map_err(failed)? else {
        return Ok(false);
    };
    if !payout.same_as(&Entry::payout(
        &binding.payment_id,
        &binding.merchant_id,
        binding.owed,
        binding.offset,
    )) || payout.sent_to_the_bank() != amount
        || tx
            .command(Scope::PayoutConfirmation, &binding.payment_id)
            .await
            .map_err(failed)?
            .is_some()
    {
        return Ok(false);
    }
    let Some(confirmed) = payout.confirmed_by_the_bank() else {
        return Ok(false);
    };
    if !confirmed.credits_the_bank(amount) {
        return Ok(false);
    }
    let inserted = sqlx::query(
        "INSERT INTO payout_movement (payment_id, transaction_number) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(payment_id)
    .bind(transaction_number)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        return Ok(false);
    }
    let checked = posting(&confirmed)
        .map_err(|_| sqlx::Error::Protocol("Invalid payout confirmation entry".into()))?;
    if !tx.record(checked).await.map_err(failed)? {
        return Ok(false);
    }
    tx.record_command(
        &Command::payout_confirmation(Some("banking-service"), &binding.payment_id),
        "CONFIRMED",
        &[confirmed.key()],
    )
    .await
    .map_err(failed)?;
    tx.commit().await?;
    Ok(true)
}

#[cfg(feature = "failpoints")]
pub async fn record_return(
    database: &Database,
    binding: &PayoutObligation,
    attempt: &Prepared<'_>,
    transaction_number: i64,
    return_number: i64,
    verifier: &Verifier,
    headers: &HeaderMap,
) -> Result<bool, sqlx::Error> {
    let Some(tx) = resolution(
        database,
        binding,
        attempt,
        return_number,
        Some(transaction_number),
        verifier,
        headers,
    )
    .await?
    else {
        return Ok(false);
    };
    Ok(commit_return(
        tx,
        binding,
        attempt.payment_id,
        attempt.amount,
        return_number,
    )
    .await?
        == Some(PayoutRecordedWhen::Now))
}

async fn commit_return(
    mut tx: Transaction<'_, Postgres>,
    binding: &PayoutObligation,
    payment_id: i64,
    amount: i64,
    return_number: i64,
) -> Result<Option<PayoutRecordedWhen>, sqlx::Error> {
    use crate::{
        application::{Books, posting},
        domain::Entry,
    };

    let failed = |_| sqlx::Error::Protocol("Could not record the payout return".into());
    let expected = Entry::payout(
        &binding.payment_id,
        &binding.merchant_id,
        binding.owed,
        binding.offset,
    );
    let Some(confirmed) = expected.confirmed_by_the_bank() else {
        return Ok(None);
    };
    if !confirmed.credits_the_bank(amount)
        || !tx
            .find_entry(&binding.entry_key)
            .await
            .map_err(failed)?
            .is_some_and(|entry| entry.same_as(&expected))
        || !tx
            .find_entry(confirmed.key())
            .await
            .map_err(failed)?
            .is_some_and(|entry| entry.same_as(&confirmed))
    {
        return Ok(None);
    }
    let reversal = confirmed.reversed_as(&Entry::returned_payout_key(&payment_id.to_string()));
    let checked = posting(&reversal)
        .map_err(|_| sqlx::Error::Protocol("Invalid payout return entry".into()))?;
    let inserted = sqlx::query(
        "INSERT INTO payout_return (payment_id, return_number) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(payment_id)
    .bind(return_number)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        let same = tx
            .find_entry(reversal.key())
            .await
            .map_err(failed)?
            .is_some_and(|entry| entry.same_as(&reversal));
        return Ok(same.then_some(PayoutRecordedWhen::Before));
    }
    if !tx.record(checked).await.map_err(failed)? {
        return Ok(None);
    }
    tx.commit().await?;
    Ok(Some(PayoutRecordedWhen::Now))
}

#[cfg(feature = "failpoints")]
async fn resolution(
    database: &Database,
    binding: &PayoutObligation,
    attempt: &Prepared<'_>,
    transaction_number: i64,
    prior_movement: Option<i64>,
    verifier: &Verifier,
    headers: &HeaderMap,
) -> Result<Option<Transaction<'static, Postgres>>, sqlx::Error> {
    if binding.payment_id != attempt.payment_id.to_string()
        || binding.merchant_id != attempt.merchant_id.to_string()
        || binding.owed.checked_sub(binding.offset) != Some(attempt.amount)
        || !verifier
            .verified_peer(headers, "money-service", "banking-service")
            .await
    {
        return Ok(None);
    }
    let mut tx = lock_budget(database).await?;
    super::payout_control::lock_obligation(&mut tx, &binding.entry_key).await?;
    let eligible = eligible(
        &mut tx,
        binding,
        attempt,
        transaction_number,
        prior_movement,
    )
    .await?;
    Ok(eligible.then_some(tx))
}

async fn eligible(
    db: &mut PgConnection,
    binding: &PayoutObligation,
    attempt: &Prepared<'_>,
    transaction_number: i64,
    prior_movement: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM payout_reservation r JOIN payout_obligation p USING (payment_id)
         WHERE r.payment_id = $2 AND r.attempt_key = $3 AND r.account_id = $4
           AND r.merchant_id = $5 AND r.sent = $6 AND r.currency = $7
           AND p.merchant_id = r.merchant_id AND p.sent = r.sent AND p.currency = r.currency
           AND p.debit_request_id = $8 AND p.entry_key = $9 AND p.owed = $10 AND p.offset_kept = $11
           AND p.provenance = 'LIVE' AND p.control_incarnation = r.incarnation
           AND p.control_revision = $12 AND p.control_revision BETWEEN 1 AND r.control_revision
           AND NOT EXISTS (SELECT 1 FROM payout_evidence_hold
                           WHERE payment_id = r.payment_id OR attempt_key = r.attempt_key)
           AND NOT EXISTS (SELECT 1 FROM payout_return
                           WHERE (payment_id = r.payment_id OR return_number IN ($1, $13))
                             AND NOT ($13::bigint IS NOT NULL AND payment_id = r.payment_id
                                      AND return_number = $1))
           AND NOT EXISTS (SELECT 1 FROM payout_cancellation
                           WHERE payment_id = r.payment_id OR transaction_number IN ($1, $13))
           AND NOT EXISTS (SELECT 1 FROM payout_movement WHERE transaction_number = $1)
           AND CASE WHEN $13::bigint IS NULL THEN
               NOT EXISTS (SELECT 1 FROM payout_movement WHERE payment_id = r.payment_id)
               AND NOT EXISTS (SELECT 1 FROM ledger_entry WHERE entry_key = 'confirmed:' || p.entry_key)
           ELSE
               EXISTS (SELECT 1 FROM payout_movement
                       WHERE payment_id = r.payment_id AND transaction_number = $13)
               AND EXISTS (SELECT 1 FROM ledger_command
                           WHERE scope = 'PAYOUT_CONFIRMATION' AND business_id = p.payment_id::text
                             AND operation = 'PAYOUT_CONFIRMATION' AND caller = 'banking-service'
                             AND result = 'CONFIRMED' AND entry_keys = ARRAY['confirmed:' || p.entry_key]::text[])
           END)",
    )
    .bind(transaction_number)
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.account_id)
    .bind(attempt.merchant_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .bind(&binding.debit_request_id)
    .bind(&binding.entry_key)
    .bind(binding.owed)
    .bind(binding.offset)
    .bind(binding.control_revision)
    .bind(prior_movement)
    .fetch_one(db)
    .await
}

async fn record(
    tx: &mut Transaction<'_, Postgres>,
    seen: Control,
    binding: &PayoutObligation,
    attempt: &str,
    account_id: Option<i64>,
    closed: bool,
) -> Result<Reservation, sqlx::Error> {
    let (Ok(payment), Ok(merchant), Some(sent)) = (
        binding.payment_id.parse::<i64>(),
        binding.merchant_id.parse::<i64>(),
        binding.owed.checked_sub(binding.offset),
    ) else {
        return Ok(Reservation::Refused);
    };
    if payment.to_string() != binding.payment_id || merchant.to_string() != binding.merchant_id {
        return Ok(Reservation::Refused);
    }
    let gate = inspect_dispatch(tx, seen, binding).await?;
    let prior = sqlx::query_as::<_, Prior>(
        "SELECT r.payment_id = $1 AND r.attempt_key = $2 AND p.debit_request_id = $3 \
         AND p.entry_key = $4 AND p.merchant_id = $5 AND p.owed = $6 AND p.offset_kept = $7 \
         AND ($8::bigint IS NULL OR p.control_revision IS NOT DISTINCT FROM $8) \
         AND r.account_id IS NOT DISTINCT FROM $9 AND r.currency = $10 \
         AND r.merchant_id = $5 AND r.sent = $11 AS same, \
         EXISTS (SELECT 1 FROM payout_movement WHERE payment_id = r.payment_id) \
         OR EXISTS (SELECT 1 FROM payout_cancellation WHERE payment_id = r.payment_id) \
         OR EXISTS (SELECT 1 FROM payout_return WHERE payment_id = r.payment_id) \
         OR EXISTS (SELECT 1 FROM payout_evidence_hold \
                    WHERE payment_id = r.payment_id OR attempt_key = r.attempt_key) \
         OR EXISTS (SELECT 1 FROM ledger_entry WHERE entry_key = 'confirmed:' || p.entry_key) \
         AS closed, r.incarnation, r.control_revision \
         FROM payout_reservation r JOIN payout_obligation p USING (payment_id) \
         WHERE r.payment_id = $1 OR r.attempt_key = $2",
    )
    .bind(payment)
    .bind(attempt)
    .bind(&binding.debit_request_id)
    .bind(&binding.entry_key)
    .bind(merchant)
    .bind(binding.owed)
    .bind(binding.offset)
    .bind(binding.control_revision)
    .bind(account_id)
    .bind(CURRENCY)
    .bind(sent)
    .fetch_all(&mut **tx)
    .await?;
    if !prior.is_empty() {
        return Ok(match prior.as_slice() {
            [reserved] if reserved.same && closed => Reservation::InquireOnly,
            [reserved] if reserved.same => reserved.answered_under(gate, seen),
            _ => Reservation::Refused,
        });
    }
    if closed || gate != DispatchEvidence::Matches {
        return Ok(Reservation::Refused);
    }
    let held: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM payout_evidence_hold WHERE payment_id = $1 OR attempt_key = $2)",
    )
    .bind(payment)
    .bind(attempt)
    .fetch_one(&mut **tx)
    .await?;
    if held {
        return Ok(Reservation::Refused);
    }
    let Some(round) = within_limits(tx, seen, merchant, &binding.merchant_id, sent).await? else {
        return Ok(Reservation::Refused);
    };
    let added = sqlx::query(
        "INSERT INTO payout_reservation (payment_id, attempt_key, currency, merchant_id, sent, \
         incarnation, control_revision, round_id, account_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         ON CONFLICT DO NOTHING",
    )
    .bind(payment)
    .bind(attempt)
    .bind(CURRENCY)
    .bind(merchant)
    .bind(sent)
    .bind(seen.incarnation)
    .bind(seen.revision)
    .bind(round)
    .bind(account_id)
    .execute(&mut **tx)
    .await?;
    Ok(if added.rows_affected() == 1 {
        Reservation::Recorded
    } else {
        Reservation::Refused
    })
}

#[derive(FromRow)]
struct Prior {
    same: bool,
    closed: bool,
    incarnation: uuid::Uuid,
    control_revision: i64,
}

impl Prior {
    fn answered_under(&self, gate: DispatchEvidence, seen: Control) -> Reservation {
        if self.closed {
            Reservation::InquireOnly
        } else if gate == DispatchEvidence::Matches && self.incarnation == seen.incarnation {
            Reservation::StillOpen {
                control_revision: self.control_revision,
            }
        } else {
            Reservation::Refused
        }
    }
}

#[derive(FromRow)]
struct Budget {
    merchant: Option<String>,
    round_id: i64,
    round_count: i64,
    round_amount: i64,
    unresolved_count: i64,
    unresolved_amount: i64,
    spent_count: i64,
    spent_amount: i64,
    held_count: i64,
    held_amount: i64,
}

impl Budget {
    fn bucket(&self) -> Option<Bucket<'_>> {
        let totals = |count: i64, amount| {
            Some(Totals {
                count: u64::try_from(count).ok()?,
                amount,
            })
        };
        Some(Bucket {
            scope: Scope {
                currency: CURRENCY,
                merchant: self.merchant.as_deref(),
            },
            round: u64::try_from(self.round_id).ok()?,
            limits: Some(Usage {
                round: totals(self.round_count, self.round_amount)?,
                unresolved: totals(self.unresolved_count, self.unresolved_amount)?,
            }),
            used: Usage {
                round: totals(self.spent_count, self.spent_amount)?,
                unresolved: totals(self.held_count, self.held_amount)?,
            },
        })
    }
}

async fn within_limits(
    db: &mut PgConnection,
    seen: Control,
    merchant: i64,
    merchant_id: &str,
    sent: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let budgets = sqlx::query_as::<_, Budget>(
        "SELECT b.merchant_id::text AS merchant, b.round_id, b.round_count, b.round_amount, \
         b.unresolved_count, b.unresolved_amount, usage.* \
         FROM payout_budget_limit b CROSS JOIN LATERAL ( \
             SELECT count(*) FILTER (WHERE current_round) AS spent_count, \
                    coalesce(sum(sent) FILTER (WHERE current_round), 0)::bigint AS spent_amount, \
                    count(*) FILTER (WHERE held) AS held_count, \
                    coalesce(sum(sent) FILTER (WHERE held), 0)::bigint AS held_amount \
             FROM (SELECT sent, incarnation = b.incarnation AND round_id = b.round_id AS current_round, \
                          h.payment_id IS NOT NULL OR (c.payment_id IS NULL AND m.payment_id IS NULL) \
                          OR (c.payment_id IS NOT NULL AND (m.payment_id IS NOT NULL \
                              OR c.verified_control_revision IS DISTINCT FROM r.control_revision)) AS held \
                   FROM payout_reservation r LEFT JOIN payout_cancellation c ON c.payment_id = r.payment_id \
                   LEFT JOIN payout_movement m ON m.payment_id = r.payment_id \
                   LEFT JOIN payout_evidence_hold h ON h.payment_id = r.payment_id \
                   WHERE currency = b.currency \
                   AND (b.merchant_id IS NULL OR merchant_id = b.merchant_id)) reservations \
         ) usage \
         WHERE NOT EXISTS (SELECT 1 FROM payout_total_limit) \
         AND b.incarnation = $1 AND b.currency = $2 AND (b.merchant_id IS NULL OR b.merchant_id = $3) \
         ORDER BY b.merchant_id NULLS FIRST",
    )
    .bind(seen.incarnation)
    .bind(CURRENCY)
    .bind(merchant)
    .fetch_all(db)
    .await?;
    let [all, one] = budgets.as_slice() else {
        return Ok(None);
    };
    let (Some(global), Some(local)) = (all.bucket(), one.bucket()) else {
        return Ok(None);
    };
    Ok(propose(CURRENCY, merchant_id, global.round, sent, global, local).map(|_| all.round_id))
}
