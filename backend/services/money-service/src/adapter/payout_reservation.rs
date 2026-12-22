use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection, Postgres, Transaction};

use super::payout_control::{Control, DispatchEvidence, WAIT_OF_A_PAYOUT, inspect_dispatch};
use crate::domain::{
    CURRENCY, PayoutObligation,
    payout_budget::{Bucket, Scope, Totals, Usage, propose},
    well_formed_request_id,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reservation {
    Recorded,
    InquireOnly,
    Refused,
}

pub async fn reserve(
    database: &Database,
    seen: Control,
    binding: &PayoutObligation,
    attempt: &str,
) -> Result<Reservation, sqlx::Error> {
    if !well_formed_request_id(attempt) {
        return Ok(Reservation::Refused);
    }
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
    let result = record(&mut tx, seen, binding, attempt).await?;
    if result == Reservation::Recorded {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    Ok(result)
}

async fn record(
    tx: &mut Transaction<'_, Postgres>,
    seen: Control,
    binding: &PayoutObligation,
    attempt: &str,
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
    let prior: Option<bool> = sqlx::query_scalar(
        "SELECT r.payment_id = $1 AND r.attempt_key = $2 AND p.debit_request_id = $3 \
         AND p.entry_key = $4 AND p.merchant_id = $5 AND p.owed = $6 AND p.offset_kept = $7 \
         AND ($8::bigint IS NULL OR p.control_revision = $8) \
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
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(same) = prior {
        return Ok(if same {
            Reservation::InquireOnly
        } else {
            Reservation::Refused
        });
    }
    if inspect_dispatch(tx, seen, binding).await? != DispatchEvidence::Matches {
        return Ok(Reservation::Refused);
    }
    let Some(round) = within_limits(tx, seen, merchant, &binding.merchant_id, sent).await? else {
        return Ok(Reservation::Refused);
    };
    let added = sqlx::query(
        "INSERT INTO payout_reservation (payment_id, attempt_key, currency, merchant_id, sent, \
         incarnation, control_revision, round_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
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
    .execute(&mut **tx)
    .await?;
    Ok(if added.rows_affected() == 1 {
        Reservation::Recorded
    } else {
        Reservation::Refused
    })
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
                    count(*) AS held_count, coalesce(sum(sent), 0)::bigint AS held_amount \
             FROM (SELECT sent, incarnation = b.incarnation AND round_id = b.round_id AS current_round \
                   FROM payout_reservation WHERE currency = b.currency \
                   AND (b.merchant_id IS NULL OR merchant_id = b.merchant_id)) reservations \
         ) usage \
         WHERE b.incarnation = $1 AND b.currency = $2 AND (b.merchant_id IS NULL OR b.merchant_id = $3) \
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
