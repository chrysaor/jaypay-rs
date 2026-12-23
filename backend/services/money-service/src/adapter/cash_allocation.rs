use std::collections::BTreeSet;

use sqlx::{PgConnection, PgPool};
use time::Date;

use super::cash_pass::{lock_day, newest_pin};
use crate::domain::{cash_match::Allocation, statement::StatementId};

#[derive(Debug, PartialEq, Eq)]
pub enum Recorded {
    Added,
    Replay,
    Conflict,
    PostingMismatch,
    Superseded,
}

#[derive(Clone, Copy, Debug)]
pub struct Evidence<'a> {
    pub digest: [u8; 32],
    pub ledger_day: Date,
    pub items: &'a [i64],
}

pub async fn allocate(
    pool: &PgPool,
    group: &Allocation<'_>,
    evidence: &Evidence<'_>,
) -> Result<Recorded, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
        .execute(&mut *tx)
        .await?;
    let mut outcome = record(&mut tx, group, evidence).await?;
    if outcome == Recorded::Added && !closed(&mut tx, group.id, evidence.items).await? {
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
    id: &StatementId,
    items: &[i64],
) -> Result<bool, sqlx::Error> {
    let closed = sqlx::query(
        "UPDATE cash_item SET closed_at = now(), judged_at = now(), state = 'UNMATCHED', detail = NULL \
         WHERE item_id = ANY($1) AND closed_at IS NULL \
           AND (side = 'LEDGER' OR (statement_day = $2 AND statement_revision = $3))",
    )
    .bind(items)
    .bind(id.day)
    .bind(id.revision)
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
    use super::*;

    #[test]
    fn posting_locks_are_bounded_and_ordered_even_for_a_large_or_reversed_batch() {
        let ids = 1..=100_000;
        let locks = posting_locks(ids.clone());
        assert_eq!(locks, posting_locks(ids.rev()));
        assert_eq!(locks, (0..64).collect::<Vec<_>>());
        assert_eq!(posting_locks([65, 1, 7, 129]), vec![1, 7]);
    }
}
