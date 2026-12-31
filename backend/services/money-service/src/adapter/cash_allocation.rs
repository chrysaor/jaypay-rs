use std::collections::BTreeSet;

use sqlx::{FromRow, PgConnection, Postgres, Transaction};
use time::Date;

use super::cash_pass::{lock_day, newest_pin};
use crate::domain::{
    Entry,
    cash_match::{Allocation, Expected, expected::payout_confirmed_by},
};

const A_RESERVED_PAYOUT_ASKED_FOR_IT: &str = "\
    SELECT EXISTS (SELECT 1 FROM payout_reservation WHERE attempt_key = $1) \
      OR EXISTS (SELECT 1 FROM payout_batch_reservation WHERE attempt_key = $1) \
      OR EXISTS (SELECT 1 FROM payout_batch_evidence WHERE return_request_id = $1)";

const RECEIPT_OF_A_BATCH: &str = "\
    SELECT coalesce(told.return_request_id, granted.attempt_key) AS request_id, batch.currency, \
      CASE told.kind WHEN 'RETURN' THEN batch.amount ELSE -batch.amount END AS amount, told.transaction_number \
    FROM payout_batch batch JOIN payout_batch_reservation granted USING (batch_id) \
    JOIN payout_batch_evidence told USING (batch_id) \
    WHERE batch.batch_id = $1 AND told.kind = $2";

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
    let Some(payment_id) = Entry::payment_of_the_payout(payout_key) else {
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

#[derive(FromRow)]
struct Receipt {
    request_id: String,
    currency: String,
    amount: Option<i64>,
    transaction_number: i64,
}

impl From<ConfirmedMovement> for Receipt {
    fn from(movement: ConfirmedMovement) -> Self {
        Self {
            request_id: movement.attempt_key,
            currency: movement.currency,
            amount: movement.amount.checked_neg(),
            transaction_number: movement.transaction_number,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Recorded {
    Added,
    Replay,
    Conflict,
    PostingMismatch,
    PayoutEvidenceMismatch,
    Superseded,
}

#[derive(Clone, Copy, Debug)]
pub struct Evidence<'a> {
    pub digest: [u8; 32],
    pub ledger_day: Date,
    pub items: &'a [i64],
}

pub async fn allocate(
    mut tx: Transaction<'_, Postgres>,
    group: &Allocation<'_>,
    evidence: &Evidence<'_>,
) -> Result<Recorded, sqlx::Error> {
    let mut outcome = record(&mut tx, group, evidence).await?;
    if outcome == Recorded::Added && !closed(&mut tx, group, evidence.items).await? {
        outcome = Recorded::Superseded;
    }
    if outcome == Recorded::Added {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    Ok(outcome)
}

fn posting_locks(lines: impl IntoIterator<Item = i64>) -> Vec<i64> {
    lines
        .into_iter()
        .map(|line| line.rem_euclid(64))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

async fn closed(
    db: &mut PgConnection,
    Allocation { id, request, .. }: &Allocation<'_>,
    items: &[i64],
) -> Result<bool, sqlx::Error> {
    let closed = sqlx::query(
        "UPDATE cash_item SET closed_at = now(), judged_at = now(), state = 'UNMATCHED', detail = NULL \
         WHERE item_id = ANY($1) AND closed_at IS NULL AND request_id = $4 \
           AND (side = 'LEDGER' OR (statement_day = $2 AND statement_revision = $3))",
    )
    .bind(items)
    .bind(id.day)
    .bind(id.revision)
    .bind(request)
    .execute(db)
    .await?
    .rows_affected();
    Ok(usize::try_from(closed).is_ok_and(|closed| closed == items.len()))
}

async fn record(
    db: &mut PgConnection,
    group: &Allocation<'_>,
    evidence: &Evidence<'_>,
) -> Result<Recorded, sqlx::Error> {
    let id = group.id;
    lock_day(db, &id.account, id.day).await?;

    let added = sqlx::query(
        "INSERT INTO cash_allocation (account, currency, request_id, statement_day, revision, batch_id, ledger_day) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING",
    )
    .bind(&id.account)
    .bind(&id.currency)
    .bind(group.request)
    .bind(id.day)
    .bind(id.revision)
    .bind(group.batch)
    .bind(evidence.ledger_day)
    .execute(&mut *db)
    .await?;
    if added.rows_affected() == 0 {
        return Ok(if same_group(db, group).await? {
            Recorded::Replay
        } else {
            Recorded::Conflict
        });
    }

    let pinned = newest_pin(db, &id.account, id.day).await?;
    if pinned != Some((id.revision, evidence.digest)) {
        return Ok(Recorded::Superseded);
    }

    for line in &group.bank {
        let saved = sqlx::query(
            "INSERT INTO cash_allocation_bank \
             (account, currency, request_id, transaction_number, amount, booked_second, booked_nanosecond) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING",
        )
        .bind(&id.account)
        .bind(&id.currency)
        .bind(group.request)
        .bind(line.transaction_number)
        .bind(line.amount)
        .bind(line.booked_at.unix_timestamp())
        .bind(i64::from(line.booked_at.nanosecond()))
        .execute(&mut *db)
        .await?;
        if saved.rows_affected() == 0 {
            return Ok(Recorded::Conflict);
        }
    }

    let locks = posting_locks(group.expected.iter().map(|item| item.line_id));
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('cash-posting'), lock_id::integer) FROM \
         (SELECT lock_id FROM unnest($1::bigint[]) AS ids(lock_id) ORDER BY lock_id) AS locks",
    )
    .bind(&locks)
    .execute(&mut *db)
    .await?;

    for item in &group.expected {
        let posted: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM ledger_line WHERE line_id = $1 AND entry_key = $2 \
             AND account_type = 'BANK' AND currency = $3 AND amount = $4)",
        )
        .bind(item.line_id)
        .bind(&item.entry_key)
        .bind(&id.currency)
        .bind(item.amount)
        .fetch_one(&mut *db)
        .await?;
        if !posted {
            return Ok(Recorded::PostingMismatch);
        }
        if !agrees_with_the_receipt_of_a_payout(db, group, item).await? {
            return Ok(Recorded::PayoutEvidenceMismatch);
        }
        let saved = sqlx::query(
            "INSERT INTO expected_cash_movement \
             (account, currency, request_id, movement, line_id, entry_key, amount) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING",
        )
        .bind(&id.account)
        .bind(&id.currency)
        .bind(group.request)
        .bind(&item.movement)
        .bind(item.line_id)
        .bind(&item.entry_key)
        .bind(item.amount)
        .execute(&mut *db)
        .await?;
        if saved.rows_affected() == 0 {
            return Ok(Recorded::Conflict);
        }
    }
    Ok(Recorded::Added)
}

async fn agrees_with_the_receipt_of_a_payout(
    db: &mut PgConnection,
    group: &Allocation<'_>,
    item: &Expected,
) -> Result<bool, sqlx::Error> {
    if let Some((step, batch_id)) = Entry::bank_step_of_a_batch(&item.entry_key) {
        let receipt: Option<Receipt> = sqlx::query_as(RECEIPT_OF_A_BATCH)
            .bind(batch_id)
            .bind(step.evidence())
            .fetch_optional(db)
            .await?;
        return Ok(receipt.is_some_and(|receipt| names(&receipt, group, item)));
    }
    if let Some(movement) = confirmed_movement(db, &item.entry_key).await? {
        return Ok(names(&movement.into(), group, item));
    }
    if payout_confirmed_by(&item.entry_key).is_some() {
        return Ok(false);
    }
    let a_reserved_payout_asked_for_it: bool = sqlx::query_scalar(A_RESERVED_PAYOUT_ASKED_FOR_IT)
        .bind(group.request)
        .fetch_one(db)
        .await?;
    Ok(!a_reserved_payout_asked_for_it)
}

fn names(receipt: &Receipt, group: &Allocation<'_>, item: &Expected) -> bool {
    receipt.request_id == group.request
        && receipt.currency == group.id.currency
        && receipt.amount == Some(item.amount)
        && matches!(
            group.bank.as_slice(),
            [line] if line.transaction_number == receipt.transaction_number
                && line.amount == item.amount
        )
}

async fn same_group(db: &mut PgConnection, group: &Allocation<'_>) -> Result<bool, sqlx::Error> {
    let id = group.id;
    let same: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM cash_allocation WHERE account = $1 AND currency = $2 \
         AND request_id = $3 AND statement_day = $4 AND revision = $5 AND batch_id IS NOT DISTINCT FROM $6)",
    )
    .bind(&id.account)
    .bind(&id.currency)
    .bind(group.request)
    .bind(id.day)
    .bind(id.revision)
    .bind(group.batch)
    .fetch_one(&mut *db)
    .await?;
    if !same {
        return Ok(false);
    }
    let bank: Vec<(i64, i64, i64, i32)> = sqlx::query_as(
        "SELECT transaction_number, amount, booked_second, booked_nanosecond FROM cash_allocation_bank \
         WHERE account = $1 AND currency = $2 AND request_id = $3 ORDER BY transaction_number",
    )
    .bind(&id.account)
    .bind(&id.currency)
    .bind(group.request)
    .fetch_all(&mut *db)
    .await?;
    if bank.len() != group.bank.len()
        || bank.iter().zip(&group.bank).any(|(saved, line)| {
            saved.0 != line.transaction_number
                || saved.1 != line.amount
                || saved.2 != line.booked_at.unix_timestamp()
                || i64::from(saved.3) != i64::from(line.booked_at.nanosecond())
        })
    {
        return Ok(false);
    }
    let posted: Vec<(String, i64, String, i64)> = sqlx::query_as(
        "SELECT movement, line_id, entry_key, amount FROM expected_cash_movement \
         WHERE account = $1 AND currency = $2 AND request_id = $3 ORDER BY movement COLLATE \"C\"",
    )
    .bind(&id.account)
    .bind(&id.currency)
    .bind(group.request)
    .fetch_all(db)
    .await?;
    Ok(posted.len() == group.expected.len()
        && posted.iter().zip(&group.expected).all(|(saved, item)| {
            saved.0 == item.movement
                && saved.1 == item.line_id
                && saved.2 == item.entry_key
                && saved.3 == item.amount
        }))
}

#[cfg(test)]
mod tests {
    use time::{Date, Month};

    use super::*;
    use crate::domain::statement::{Line, StatementId};

    #[test]
    fn a_receipt_names_one_line_of_its_number_request_amount_and_currency_and_no_other() {
        let id = StatementId {
            account: "settlement".into(),
            currency: "KRW".into(),
            day: Date::from_calendar_date(2026, Month::January, 11).unwrap(),
            revision: 1,
        };
        let line = |transaction_number, amount| Line {
            source: id.clone(),
            transaction_number,
            request_id: "settlement-71-2".into(),
            amount,
            booked_at: id.day.midnight().assume_utc(),
        };
        let entry = |amount| Expected {
            movement: "confirmed:payout:71".into(),
            account: id.account.clone(),
            currency: id.currency.clone(),
            request_id: "settlement-71-2".into(),
            line_id: 1,
            entry_key: "confirmed:payout:71".into(),
            amount,
        };
        let whole = receipt().into();
        let named = |receipt: &Receipt, request: &str, bank: &[Line], amount| {
            let item = entry(amount);
            let group = Allocation {
                id: &id,
                request,
                batch: None,
                bank: bank.iter().collect(),
                expected: vec![&item],
            };
            names(receipt, &group, &item)
        };

        assert!(named(&whole, "settlement-71-2", &[line(100, -3000)], -3000));
        assert!(!named(
            &whole,
            "settlement-71-2",
            &[line(101, -3000)],
            -3000
        ));
        assert!(!named(
            &whole,
            "settlement-71-3",
            &[line(100, -3000)],
            -3000
        ));
        assert!(!named(
            &whole,
            "settlement-71-2",
            &[line(100, -2900)],
            -3000
        ));
        assert!(!named(
            &whole,
            "settlement-71-2",
            &[line(100, -2900)],
            -2900
        ));
        assert!(!named(&whole, "settlement-71-2", &[line(100, 3000)], 3000));
        assert!(!named(&whole, "settlement-71-2", &[], -3000));
        assert!(!named(
            &whole,
            "settlement-71-2",
            &[line(100, -3000), line(101, -3000)],
            -3000
        ));
        let dollars = ConfirmedMovement {
            currency: "USD".into(),
            ..receipt()
        };
        assert!(!named(
            &dollars.into(),
            "settlement-71-2",
            &[line(100, -3000)],
            -3000
        ));
        let least = ConfirmedMovement {
            amount: i64::MIN,
            ..receipt()
        };
        assert!(!named(
            &least.into(),
            "settlement-71-2",
            &[line(100, i64::MIN)],
            i64::MIN
        ));
    }

    fn receipt() -> ConfirmedMovement {
        ConfirmedMovement {
            payment_id: 71,
            merchant_id: 5,
            account_id: 9,
            attempt_key: "settlement-71-2".into(),
            amount: 3000,
            currency: "KRW".into(),
            transaction_number: 100,
        }
    }

    #[test]
    fn posting_locks_are_bounded_and_ordered_even_for_a_large_or_reversed_batch() {
        let ids = 1..=100_000;
        let locks = posting_locks(ids.clone());
        assert_eq!(locks, posting_locks(ids.rev()));
        assert_eq!(locks, (0..64).collect::<Vec<_>>());
        assert_eq!(posting_locks([65, 1, 7, 129]), vec![1, 7]);
    }
}
