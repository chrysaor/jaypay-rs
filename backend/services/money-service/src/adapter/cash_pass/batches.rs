use sqlx::FromRow;
use tokio::time::Instant;
use uuid::Uuid;

use super::{CashPass, Lease, Start, pairs::Group};
use crate::{
    adapter::payout_batch::matched::{StepOfABatch, step_that_posted},
    domain::{
        CURRENCY,
        cash_match::{Batch, Expected},
        payout_batch::BatchStep,
    },
};

const NAME_THE_CONFIRMED: &str = "WITH part AS MATERIALIZED ( \
       SELECT item_id, entry_key FROM cash_item \
       WHERE account = $1 AND currency = $2 AND closed_at IS NULL AND judged_at IS NULL \
         AND request_id IS NULL AND detail = 'PAYOUT_WITHOUT_RESERVATION' \
       ORDER BY item_id LIMIT $3), \
     named AS ( \
       SELECT part.item_id, reservation.attempt_key FROM part \
       LEFT JOIN payout_obligation payout ON payout.entry_key = substr(part.entry_key, length($4) + 1) \
       LEFT JOIN payout_batch_item own ON own.payment_id = payout.payment_id AND own.released_at IS NULL \
       LEFT JOIN payout_batch batch ON batch.batch_id = own.batch_id AND batch.closed_as = 'MOVED' \
       LEFT JOIN payout_batch_reservation reservation ON reservation.batch_id = batch.batch_id) \
     UPDATE cash_item item SET request_id = named.attempt_key, \
       state = CASE WHEN named.attempt_key IS NULL THEN item.state ELSE 'UNMATCHED' END, \
       detail = CASE WHEN named.attempt_key IS NULL THEN item.detail END, \
       judged_at = CASE WHEN named.attempt_key IS NULL THEN now() END \
     FROM named WHERE item.item_id = named.item_id";

const NAME_THE_RETURNED: &str = "UPDATE cash_item item SET request_id = $4, state = 'UNMATCHED', \
       detail = NULL, judged_at = NULL \
     FROM payout_batch_item own JOIN payout_obligation payout USING (payment_id) \
     JOIN ledger_line line ON line.entry_key = $5 || payout.entry_key AND line.account_type = 'BANK' \
     WHERE own.batch_id = $3 AND item.line_id = line.line_id AND item.account = $1 AND item.currency = $2 \
       AND item.closed_at IS NULL AND item.request_id IS DISTINCT FROM $4";

const ENTRIES: &str = "SELECT line_id, entry_key, amount FROM cash_item WHERE item_id = ANY($1)";

const ITEMS_NAMED_AT_ONCE: i64 = 5000;

const RETURNED_AND_LISTED: &str = "SELECT evidence.batch_id, line.request_id FROM payout_batch_evidence evidence \
     JOIN cash_item line ON line.account = $1 AND line.currency = $2 \
       AND line.transaction_number = evidence.transaction_number \
     WHERE evidence.kind = 'RETURN' AND line.closed_at IS NULL \
       AND (line.detail IS NULL OR line.detail NOT IN ('ALLOCATED_LINE_CHANGED', 'ALLOCATED_LINE_WITHDRAWN')) \
     ORDER BY evidence.batch_id";

#[derive(FromRow)]
struct EntryOfTheGroup {
    line_id: i64,
    entry_key: String,
    amount: i64,
}

pub(super) struct GroupOfABatch {
    pub(super) id: Uuid,
    pub(super) step: BatchStep,
    pub(super) batch: Batch,
}

impl CashPass {
    pub(super) async fn batches_named(
        &self,
        lease: Lease,
        start: &Start,
    ) -> Result<bool, sqlx::Error> {
        loop {
            if !self.renewed(lease).await? {
                return Ok(false);
            }
            let read = self
                .while_held(
                    lease,
                    sqlx::query(NAME_THE_CONFIRMED)
                        .bind(&start.account)
                        .bind(CURRENCY)
                        .bind(ITEMS_NAMED_AT_ONCE)
                        .bind(BatchStep::Moved.prefix()),
                )
                .await?;
            match read {
                None => return Ok(false),
                Some(read) if read < ITEMS_NAMED_AT_ONCE.unsigned_abs() => break,
                Some(_) => {}
            }
        }
        let returned: Vec<(Uuid, String)> = self
            .within(
                sqlx::query_as(RETURNED_AND_LISTED)
                    .bind(&start.account)
                    .bind(CURRENCY)
                    .fetch_all(&self.pool),
            )
            .await?;
        let mut renewed_at = Instant::now();
        for (batch_id, request) in returned {
            if renewed_at.elapsed() >= self.timing.a_step_takes_at_most {
                if !self.renewed(lease).await? {
                    return Ok(false);
                }
                renewed_at = Instant::now();
            }
            let named = self
                .while_held(
                    lease,
                    sqlx::query(NAME_THE_RETURNED)
                        .bind(&start.account)
                        .bind(CURRENCY)
                        .bind(batch_id)
                        .bind(request)
                        .bind(BatchStep::TakenBack.prefix()),
                )
                .await?;
            if named.is_none() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn while_held(
        &self,
        lease: Lease,
        write: sqlx::query::Query<'_, sqlx::Postgres, sqlx::postgres::PgArguments>,
    ) -> Result<Option<u64>, sqlx::Error> {
        self.within(async {
            let Some(mut transaction) = self.held(lease).await? else {
                return Ok(None);
            };
            let written = write.execute(&mut *transaction).await?.rows_affected();
            transaction.commit().await?;
            Ok(Some(written))
        })
        .await
    }

    pub(super) async fn entries_of(
        &self,
        start: &Start,
        group: &Group,
    ) -> Result<(Vec<Expected>, Option<GroupOfABatch>), sqlx::Error> {
        let Some((step, payout_key)) = BatchStep::that_posted(&group.entry_key) else {
            return Ok((vec![group.its_one_entry(&start.account)], None));
        };
        self.within(async {
            let mut connection = self.pool.acquire().await?;
            let entries: Vec<EntryOfTheGroup> = sqlx::query_as(ENTRIES)
                .bind(&group.ledger_items)
                .fetch_all(&mut *connection)
                .await?;
            let expected = entries
                .into_iter()
                .map(|entry| Expected {
                    movement: entry.entry_key.clone(),
                    account: start.account.clone(),
                    currency: CURRENCY.to_owned(),
                    request_id: group.request_id.clone(),
                    line_id: entry.line_id,
                    entry_key: entry.entry_key,
                    amount: entry.amount,
                })
                .collect();
            let batch = step_that_posted(&mut connection, step, payout_key)
                .await?
                .map(
                    |StepOfABatch {
                         batch_id,
                         transaction_number,
                         entry_keys,
                     }| GroupOfABatch {
                        id: batch_id,
                        step,
                        batch: Batch {
                            id: step.allocation_of(batch_id),
                            transactions: transaction_number.into_iter().collect(),
                            movements: entry_keys,
                        },
                    },
                );
            Ok((expected, batch))
        })
        .await
    }
}
