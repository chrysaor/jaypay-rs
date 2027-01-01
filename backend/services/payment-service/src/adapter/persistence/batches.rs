use std::collections::HashSet;

use jaypay_business_zone::BusinessZone;
use sqlx::{Row, postgres::PgRow};
use time::{Date, OffsetDateTime};

use super::{PgStore, failed, member, payment, unreadable};
use crate::{
    adapter::ledger_findings,
    application::{PayoutBatches, PayoutFindings, PayoutStanding, PayoutStandings, StoreFailed},
    domain::{
        MembershipId, Payment, StartedPayout,
        payout_batch::{
            BatchFollowed, BatchKept, BatchOutcome, BatchStage, BatchWait, MerchantDue,
            PageSettled, PayoutBatch, QuotedForBatch,
        },
        payout_doubt::PayoutsInDoubt,
        payout_limit::PayoutWait,
    },
};

macro_rules! in_a_batch_that_counts {
    () => {
        "EXISTS (SELECT 1 FROM payout_batch_payment linked JOIN payout_batch USING (batch_id) \
                 WHERE linked.payment_id = payment.payment_id \
                   AND (payout_batch.outcome IS NULL \
                        OR (payout_batch.outcome = 'MOVED' AND payout_batch.return_number IS NULL)))"
    };
}

macro_rules! settled_and_sent_back {
    () => {
        concat!(
            "(payment.payment_status = 'SETTLED' AND payment.payout_owed > payment.payout_offset \
              AND EXISTS (SELECT 1 FROM payout_batch_payment linked JOIN payout_batch USING (batch_id) \
                          WHERE linked.payment_id = payment.payment_id \
                            AND payout_batch.return_number IS NOT NULL) \
              AND NOT ",
            in_a_batch_that_counts!(),
            ")"
        )
    };
}

macro_rules! due_columns {
    () => {
        "payment.franchise_id, payment.payout, payment.refunded_amount, payment.refunded_fee, \
         payment.payout_owed, payment.payout_offset"
    };
}

macro_rules! started_for_a_batch {
    () => {
        concat!(
            "payment.payment_status = 'PAID' AND payment.payout_owed IS NOT NULL \
             AND EXISTS (SELECT 1 FROM payout_preparation started \
                         WHERE started.payment_id = payment.payment_id AND started.claimed_at IS NULL \
                           AND started.batch_source IS NOT NULL) \
             AND NOT ",
            in_a_batch_that_counts!()
        )
    };
}

macro_rules! new_on_the_day {
    ($day:literal, $zone:literal) => {
        concat!(
            "(payment.payout_owed IS NULL AND payment.payout_started_at IS NULL AND payment.approved_at < (",
            $day,
            "::date::timestamp AT TIME ZONE ",
            $zone,
            "))"
        )
    };
}

macro_rules! merchants_due {
    () => {
        concat!(
            "SELECT due.franchise_id, \
                    count(*) FILTER (WHERE payout_owed IS NULL) AS new_payments, \
                    coalesce(sum(payout - refunded_amount + refunded_fee) FILTER (WHERE payout_owed IS NULL), 0)::bigint AS new_amount, \
                    coalesce(sum(payout_owed - payout_offset) FILTER (WHERE payout_owed IS NOT NULL), 0)::bigint AS started_amount, \
                    EXISTS (SELECT 1 FROM payout_batch earlier \
                            WHERE earlier.merchant_id = due.franchise_id AND earlier.outcome IS NULL) AS open_batch \
             FROM (SELECT ",
            due_columns!(),
            " FROM payment WHERE ($3::bigint IS NULL OR payment.franchise_id = $3) AND ",
            payable_where!(),
            " AND (",
            new_on_the_day!("$1", "$2"),
            " OR (",
            started_for_a_batch!(),
            ")) UNION ALL SELECT ",
            due_columns!(),
            " FROM payout_batch sent_back \
                   JOIN payout_batch_payment of_it ON of_it.batch_id = sent_back.batch_id \
                   JOIN payment ON payment.payment_id = of_it.payment_id \
                   WHERE sent_back.return_number IS NOT NULL \
                     AND ($3::bigint IS NULL OR sent_back.merchant_id = $3) \
                     AND payment.payment_status = 'SETTLED' AND payment.payout_owed > payment.payout_offset \
                     AND NOT EXISTS (SELECT 1 FROM payout_batch_payment again \
                                     JOIN payout_batch later ON later.batch_id = again.batch_id \
                                     WHERE again.payment_id = payment.payment_id \
                                       AND later.batch_id > sent_back.batch_id \
                                       AND later.return_number IS NOT NULL) \
                     AND NOT ",
            in_a_batch_that_counts!(),
            " AND ",
            merchant_is_paid!("payment.franchise_id"),
            " AND NOT ",
            merchant_mismatched!("payment.franchise_id"),
            ") due WHERE NOT EXISTS (SELECT 1 FROM payout_batch today \
                                     WHERE today.merchant_id = due.franchise_id AND today.payout_day = $1) \
             GROUP BY due.franchise_id ORDER BY due.franchise_id"
        )
    };
}

pub const MERCHANTS_DUE: &str = merchants_due!();

fn due(row: &PgRow) -> Result<MerchantDue, StoreFailed> {
    Ok(MerchantDue {
        merchant: member(row, "franchise_id")?,
        new_payments: row.try_get("new_payments").map_err(failed)?,
        new_amount: row.try_get("new_amount").map_err(failed)?,
        started_amount: row.try_get("started_amount").map_err(failed)?,
        open_batch: row.try_get("open_batch").map_err(failed)?,
    })
}

pub(super) fn batch(row: &PgRow) -> Result<PayoutBatch, StoreFailed> {
    Ok(PayoutBatch {
        batch_id: row.try_get("batch_id").map_err(failed)?,
        merchant: member(row, "merchant_id")?,
        payout_day: row.try_get("payout_day").map_err(failed)?,
        amount: row.try_get("amount").map_err(failed)?,
        payments: row.try_get("payments").map_err(failed)?,
        made_at: row.try_get("made_at").map_err(failed)?,
    })
}

fn stage(row: &PgRow) -> Result<BatchStage, StoreFailed> {
    let is = |column| row.try_get::<bool, _>(column).map_err(failed);
    Ok(if is("settled")? {
        BatchStage::Settled
    } else if is("moved")? {
        BatchStage::Settling
    } else if is("linked")? {
        BatchStage::Open
    } else {
        BatchStage::Linking {
            after: row.try_get("linked_to").map_err(failed)?,
        }
    })
}

impl PayoutFindings for PgStore {
    async fn payouts_in_doubt(&self) -> Result<PayoutsInDoubt, StoreFailed> {
        ledger_findings::payouts_in_doubt(self.database.pool())
            .await
            .map_err(failed)
    }
}

impl PayoutBatches for PgStore {
    async fn now(&self) -> Result<OffsetDateTime, StoreFailed> {
        sqlx::query_scalar("SELECT now()")
            .fetch_one(self.database.pool())
            .await
            .map_err(failed)
    }

    async fn merchants_due(
        &self,
        payout_day: Date,
        zone: &BusinessZone,
    ) -> Result<Vec<MerchantDue>, StoreFailed> {
        self.rows(
            sqlx::query(MERCHANTS_DUE)
                .bind(payout_day)
                .bind(zone.name())
                .bind(None::<i64>),
        )
        .await?
        .iter()
        .map(due)
        .collect()
    }

    async fn due_of(
        &self,
        merchant: &MembershipId,
        payout_day: Date,
        zone: &BusinessZone,
    ) -> Result<Option<MerchantDue>, StoreFailed> {
        self.row(
            sqlx::query(MERCHANTS_DUE)
                .bind(payout_day)
                .bind(zone.name())
                .bind(merchant.number()),
        )
        .await?
        .as_ref()
        .map(due)
        .transpose()
    }

    async fn payouts_to_ask_again(
        &self,
        merchant: &MembershipId,
        after: i64,
        limit: u16,
    ) -> Result<Vec<Payment>, StoreFailed> {
        self.payments(
            sqlx::query(concat!(
                "SELECT ",
                columns!(),
                " FROM payment WHERE payment.franchise_id = $1 AND payment.payment_id > $2 \
                    AND (payout_posted_at IS NULL OR payout_owed = payout_offset) AND ",
                started_for_a_batch!(),
                " AND ",
                payable_where!(),
                " ORDER BY payment_id LIMIT $3"
            ))
            .bind(merchant.number())
            .bind(after)
            .bind(i64::from(limit)),
        )
        .await
    }

    async fn quote_for_a_batch(
        &self,
        merchant: &MembershipId,
        payout_day: Date,
        zone: &BusinessZone,
        limit: u16,
    ) -> Result<QuotedForBatch, StoreFailed> {
        let mut tx = self.database.begin().await.map_err(failed)?;
        let locked: bool = sqlx::query_scalar(
            "SELECT pg_try_advisory_xact_lock(hashtextextended('merchant-payouts:' || $1, 0))",
        )
        .bind(merchant.number())
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        if !locked {
            return Ok(QuotedForBatch::AnotherRunQuotes);
        }
        let next: Vec<i64> = sqlx::query_scalar(concat!(
            "SELECT payment_id FROM payment WHERE payment.franchise_id = $1 AND ",
            new_on_the_day!("$2", "$3"),
            " AND ",
            payable_where!(),
            " ORDER BY payment_id LIMIT $4 FOR UPDATE"
        ))
        .bind(merchant.number())
        .bind(payout_day)
        .bind(zone.name())
        .bind(i64::from(limit))
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?;
        if next.is_empty() {
            return Ok(QuotedForBatch::NothingLeft);
        }
        let balance = sqlx::query(concat!(
            "SELECT ",
            owed_to_merchant!("$1"),
            "::bigint AS owed, ",
            owed_by_merchant!("$1", "('SUCCEEDED')"),
            "::bigint AS receivable"
        ))
        .bind(merchant.number())
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        let owed: i64 = balance.try_get("owed").map_err(failed)?;
        let mut receivable: i64 = balance.try_get("receivable").map_err(failed)?;
        let negative = owed < receivable;
        sqlx::query(
            "UPDATE merchant SET negative_balance_since = \
                 CASE WHEN $2 THEN coalesce(negative_balance_since, now()) END \
             WHERE merchant_id = $1 AND (negative_balance_since IS NOT NULL) <> $2",
        )
        .bind(merchant.number())
        .bind(negative)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        if negative {
            tx.commit().await.map_err(failed)?;
            return Ok(QuotedForBatch::BalanceNegative);
        }
        let still_payable: Vec<Payment> = sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM payment WHERE payment_id = ANY($1) AND payout_owed IS NULL AND payout_started_at IS NULL AND ",
            payable_where!(),
            " ORDER BY payment_id"
        ))
        .bind(&next)
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?
        .iter()
        .map(payment)
        .collect::<Result<_, _>>()?;
        let started: Vec<StartedPayout> = still_payable
            .iter()
            .map(|paid| {
                let started = StartedPayout::of(paid.payout_due(), receivable);
                receivable -= started.offset;
                started
            })
            .collect();
        let ids: Vec<i64> = still_payable.iter().map(|paid| paid.id).collect();
        let fees: Vec<i64> = still_payable.iter().map(Payment::fee_kept).collect();
        let quotes: Vec<(i64, i64)> = sqlx::query_as(
            "WITH quoted AS ( \
                 UPDATE payment SET payout_started_at = coalesce(payout_started_at, now()), \
                     payout_owed = given.owed, payout_offset = given.kept, payout_fee = given.fee, \
                     payout_quote = payout_quote + 1, payout_posted_at = NULL \
                 FROM unnest($1::bigint[], $2::bigint[], $3::bigint[], $4::bigint[]) AS given(id, owed, kept, fee) \
                 WHERE payment.payment_id = given.id RETURNING payment.payment_id, payment.payout_quote), \
             compared AS ( \
                 INSERT INTO payment_ledger_late_payout (payment_id) SELECT payment_id FROM quoted \
                 ON CONFLICT DO NOTHING), \
             started AS ( \
                 INSERT INTO payout_preparation (payment_id, batch_source) SELECT payment_id, 'QUOTE' FROM quoted \
                 ON CONFLICT (payment_id) DO UPDATE SET batch_source = 'QUOTE' \
                 WHERE payout_preparation.claimed_at IS NULL AND payout_preparation.batch_source IS NULL) \
             SELECT payment_id, payout_quote FROM quoted ORDER BY payment_id",
        )
        .bind(&ids)
        .bind(started.iter().map(|payout| payout.owed).collect::<Vec<_>>())
        .bind(started.iter().map(|payout| payout.offset).collect::<Vec<_>>())
        .bind(&fees)
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?;
        if quotes.len() != ids.len() {
            return Err(unreadable("payout_quote"));
        }
        tx.commit().await.map_err(failed)?;
        Ok(QuotedForBatch::Payouts(
            still_payable
                .into_iter()
                .zip(started)
                .zip(quotes)
                .map(|((mut paid, started), (_, quote))| {
                    paid.payout = Some(started.quoted(quote, paid.fee_kept()));
                    paid
                })
                .collect(),
        ))
    }

    async fn note_what_the_ledger_took(
        &self,
        permits: &[i64],
        recorded: &[&Payment],
    ) -> Result<HashSet<i64>, StoreFailed> {
        let mut tx = self.database.begin().await.map_err(failed)?;
        sqlx::query(
            "UPDATE payout_effect_permit open SET closed_at = now(), \
               closed_as = CASE WHEN open.permit_id = answered.permit_id THEN 'RETURNED' ELSE 'ANSWERED_LATER' END \
             FROM payout_effect_permit answered \
             WHERE answered.permit_id = ANY($1) AND open.closed_at IS NULL \
               AND open.effect = answered.effect AND open.request_id = answered.request_id \
               AND open.permit_id <= answered.permit_id",
        )
        .bind(permits)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        let ids: Vec<i64> = recorded.iter().map(|payout| payout.id).collect();
        let quotes: Vec<i64> = recorded
            .iter()
            .map(|payout| payout.payout_quote())
            .collect();
        let in_force: Vec<i64> = sqlx::query_scalar(
            "WITH answered AS ( \
                 SELECT payment.payment_id FROM payment \
                 JOIN unnest($1::bigint[], $2::bigint[]) AS told (payment_id, quote) USING (payment_id) \
                 WHERE payment.payout_owed IS NOT NULL AND payment.payout_quote = told.quote \
                 ORDER BY payment.payment_id FOR UPDATE OF payment) \
             UPDATE payment SET payout_posted_at = coalesce(payout_posted_at, now()), \
                 settlement_hold = NULL, settlement_held_at = NULL \
             FROM answered WHERE payment.payment_id = answered.payment_id RETURNING payment.payment_id",
        )
        .bind(&ids)
        .bind(&quotes)
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(in_force.into_iter().collect())
    }

    async fn payouts_without_an_answer(&self, merchant: &MembershipId) -> Result<i64, StoreFailed> {
        sqlx::query_scalar(concat!(
            "SELECT count(*) FROM payment WHERE payment.franchise_id = $1 \
               AND payout_posted_at IS NULL AND settlement_hold IS NULL AND ",
            started_for_a_batch!()
        ))
        .bind(merchant.number())
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)
    }

    async fn keep_batch(&self, batch: &PayoutBatch) -> Result<BatchKept, StoreFailed> {
        let kept = self
            .changed(
                sqlx::query(
                    "INSERT INTO payout_batch (batch_id, merchant_id, payout_day, amount, payments, made_at) \
                     VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
                )
                .bind(batch.batch_id)
                .bind(batch.merchant.number())
                .bind(batch.payout_day)
                .bind(batch.amount)
                .bind(batch.payments)
                .bind(batch.made_at),
            )
            .await?;
        if kept {
            return Ok(BatchKept::Changed);
        }
        let known = self
            .row(
                sqlx::query(
                    "SELECT batch_id, merchant_id, payout_day, amount, payments, made_at \
                     FROM payout_batch WHERE batch_id = $1",
                )
                .bind(batch.batch_id),
            )
            .await?
            .as_ref()
            .map(self::batch)
            .transpose()?;
        Ok(if known.as_ref() == Some(batch) {
            BatchKept::KnownBefore
        } else {
            BatchKept::OfOtherFacts
        })
    }

    async fn link_payments(
        &self,
        batch: &PayoutBatch,
        payments: &[i64],
    ) -> Result<Option<Vec<Payment>>, StoreFailed> {
        let mut tx = self.database.begin().await.map_err(failed)?;
        let linked_to: Option<i64> =
            sqlx::query_scalar("SELECT linked_to FROM payout_batch WHERE batch_id = $1 FOR UPDATE")
                .bind(batch.batch_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(failed)?;
        let new: Vec<i64> = payments
            .iter()
            .copied()
            .filter(|payment| linked_to.is_none_or(|last| *payment > last))
            .collect();
        let Some(last) = new.iter().max() else {
            return Ok(Some(Vec::new()));
        };
        let taken: Vec<Payment> = sqlx::query(concat!(
            "UPDATE payment SET payout_posted_at = coalesce(payout_posted_at, now()), \
                                settlement_hold = NULL, settlement_held_at = NULL \
             WHERE payment_id = ANY($1) AND franchise_id = $2 AND payout_owed > payout_offset \
               AND (payment_status = 'PAID' OR ",
            settled_and_sent_back!(),
            ") RETURNING ",
            columns!()
        ))
        .bind(&new)
        .bind(batch.merchant.number())
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?
        .iter()
        .map(payment)
        .collect::<Result<_, _>>()?;
        if taken.len() != new.len() {
            return Ok(None);
        }
        sqlx::query(
            "INSERT INTO payout_batch_payment (batch_id, payment_id) SELECT $1, unnest($2::bigint[])",
        )
        .bind(batch.batch_id)
        .bind(&new)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        sqlx::query(
            "UPDATE payout_batch SET linked_to = $2, linked_payments = linked_payments + $3, \
                    linked_amount = linked_amount + $4 WHERE batch_id = $1",
        )
        .bind(batch.batch_id)
        .bind(last)
        .bind(i64::try_from(taken.len()).map_err(|_| unreadable("payments"))?)
        .bind(taken.iter().map(Payment::payout_sent).sum::<i64>())
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(Some(taken))
    }

    async fn linked_whole(&self, batch: &PayoutBatch) -> Result<bool, StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payout_batch SET linked_at = coalesce(linked_at, now()) \
                 WHERE batch_id = $1 AND linked_payments = $2 AND linked_amount = $3",
            )
            .bind(batch.batch_id)
            .bind(batch.payments)
            .bind(batch.amount),
        )
        .await
    }

    async fn settle_what_the_offset_took_whole(&self, payment: i64) -> Result<bool, StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payment SET payment_status = 'SETTLED', settled_at = now() \
                 WHERE payment_id = $1 AND payment_status = 'PAID' \
                   AND payout_owed = payout_offset AND payout_posted_at IS NOT NULL",
            )
            .bind(payment),
        )
        .await
    }

    async fn settle_payments(
        &self,
        batch: &PayoutBatch,
        limit: u16,
    ) -> Result<PageSettled, StoreFailed> {
        let mut tx = self.database.begin().await.map_err(failed)?;
        let place: Option<(i64, bool)> = sqlx::query_as(
            "SELECT coalesce(settled_to, 0), settled_at IS NOT NULL FROM payout_batch \
             WHERE batch_id = $1 AND outcome = 'MOVED' AND return_number IS NULL FOR UPDATE",
        )
        .bind(batch.batch_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(failed)?;
        let settled_to = match place {
            None => return Ok(PageSettled::OfOtherFacts),
            Some((_, true)) => {
                return Ok(PageSettled::Page {
                    settled: Vec::new(),
                    more: false,
                });
            }
            Some((settled_to, false)) => settled_to,
        };
        let next: Vec<i64> = sqlx::query_scalar(
            "SELECT payment_id FROM payout_batch_payment WHERE batch_id = $1 AND payment_id > $2 \
             ORDER BY payment_id LIMIT $3",
        )
        .bind(batch.batch_id)
        .bind(settled_to)
        .bind(i64::from(limit))
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?;
        let Some(last) = next.last() else {
            return Ok(PageSettled::OfOtherFacts);
        };
        let settled: Vec<Payment> = sqlx::query(concat!(
            "UPDATE payment SET payment_status = 'SETTLED', settled_at = statement_timestamp() \
             WHERE payment_id = ANY($1) AND payment_status = 'PAID' AND payout_posted_at IS NOT NULL \
             RETURNING ",
            columns!()
        ))
        .bind(&next)
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?
        .iter()
        .map(payment)
        .collect::<Result<_, _>>()?;
        let settled_before: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM payment WHERE payment_id = ANY($1) AND payment_id <> ALL($2) \
               AND payment_status = 'SETTLED' \
               AND EXISTS (SELECT 1 FROM payout_batch_payment linked JOIN payout_batch USING (batch_id) \
                           WHERE linked.payment_id = payment.payment_id AND linked.batch_id <> $3 \
                             AND payout_batch.return_number IS NOT NULL)",
        )
        .bind(&next)
        .bind(settled.iter().map(|payment| payment.id).collect::<Vec<_>>())
        .bind(batch.batch_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        if usize::try_from(settled_before).ok() != next.len().checked_sub(settled.len()) {
            return Ok(PageSettled::OfOtherFacts);
        }
        let whole: bool = sqlx::query_scalar(
            "UPDATE payout_batch SET settled_to = $2, settled_payments = settled_payments + $3, \
                    settled_at = CASE WHEN settled_payments + $3 = payments THEN now() END \
             WHERE batch_id = $1 RETURNING settled_at IS NOT NULL",
        )
        .bind(batch.batch_id)
        .bind(last)
        .bind(i64::try_from(next.len()).map_err(|_| unreadable("payments"))?)
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(PageSettled::Page {
            settled,
            more: !whole,
        })
    }

    async fn any_batch(&self) -> Result<bool, StoreFailed> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM payout_batch)")
            .fetch_one(self.database.pool())
            .await
            .map_err(failed)
    }

    async fn batches_to_follow(&self) -> Result<Vec<BatchFollowed>, StoreFailed> {
        self.rows(sqlx::query(concat!(
            "SELECT batch_id, merchant_id, payout_day, amount, payments, made_at, \
                    linked_to, linked_at IS NOT NULL AS linked, \
                    outcome IS NOT NULL AS moved, settled_at IS NOT NULL AS settled, ",
            merchant_is_paid!("payout_batch.merchant_id"),
            " AND NOT ",
            merchant_mismatched!("payout_batch.merchant_id"),
            " AS may_be_sent FROM payout_batch \
             WHERE outcome IS NULL OR (outcome = 'MOVED' AND (settled_at IS NULL \
                 OR (return_told_at IS NOT NULL AND return_number IS NULL))) \
             ORDER BY random()"
        )))
        .await?
        .iter()
        .map(|row| {
            Ok(BatchFollowed {
                batch: batch(row)?,
                stage: stage(row)?,
                may_be_sent: row.try_get("may_be_sent").map_err(failed)?,
            })
        })
        .collect()
    }

    async fn conclude_batch(
        &self,
        batch: &PayoutBatch,
        outcome: BatchOutcome,
    ) -> Result<BatchKept, StoreFailed> {
        let mut tx = self.database.begin().await.map_err(failed)?;
        let held: Option<(Option<String>, Option<i64>, bool)> = sqlx::query_as(
            "SELECT outcome, transaction_number, linked_at IS NOT NULL FROM payout_batch \
             WHERE batch_id = $1 FOR UPDATE",
        )
        .bind(batch.batch_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(failed)?;
        let Some((None, _, true)) = held else {
            return Ok(match held {
                Some((Some(known), number, _))
                    if known == outcome.name() && number == outcome.transaction_number() =>
                {
                    BatchKept::KnownBefore
                }
                _ => BatchKept::OfOtherFacts,
            });
        };
        sqlx::query(
            "UPDATE payout_batch SET outcome = $2, transaction_number = $3, return_number = $4, \
                    concluded_at = now() WHERE batch_id = $1",
        )
        .bind(batch.batch_id)
        .bind(outcome.name())
        .bind(outcome.transaction_number())
        .bind(outcome.return_number())
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(BatchKept::Changed)
    }

    async fn note_return(
        &self,
        batch: &PayoutBatch,
        transaction_number: i64,
        return_number: i64,
    ) -> Result<BatchKept, StoreFailed> {
        let noted = self
            .changed(
                sqlx::query(
                    "UPDATE payout_batch SET return_number = $3 \
                     WHERE batch_id = $1 AND outcome = 'MOVED' AND transaction_number = $2 \
                       AND return_number IS NULL",
                )
                .bind(batch.batch_id)
                .bind(transaction_number)
                .bind(return_number),
            )
            .await?;
        if noted {
            return Ok(BatchKept::Changed);
        }
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM payout_batch \
                            WHERE batch_id = $1 AND transaction_number = $2 AND return_number = $3)",
        )
        .bind(batch.batch_id)
        .bind(transaction_number)
        .bind(return_number)
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)?;
        Ok(if known {
            BatchKept::KnownBefore
        } else {
            BatchKept::OfOtherFacts
        })
    }

    async fn keep_waiting(
        &self,
        merchant: &MembershipId,
        wait: &BatchWait,
    ) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "INSERT INTO payout_batch_wait AS kept \
                   (merchant_id, reason, since, amount, waits_for, account_id) \
                 VALUES ($1, $2, coalesce($3, now()), $4, $5, $6) \
                 ON CONFLICT (merchant_id) DO UPDATE SET reason = EXCLUDED.reason, \
                     amount = EXCLUDED.amount, waits_for = EXCLUDED.waits_for, \
                     account_id = EXCLUDED.account_id, noted_at = now(), \
                     since = CASE WHEN kept.reason = EXCLUDED.reason \
                                  THEN least(kept.since, EXCLUDED.since) ELSE EXCLUDED.since END",
            )
            .bind(merchant.number())
            .bind(wait.reason.as_ref())
            .bind(wait.since)
            .bind(wait.amount)
            .bind(wait.waits_for)
            .bind(wait.account.map(|account| account.0)),
        )
        .await
        .map(drop)
    }

    async fn stop_waiting(&self, merchant: &MembershipId) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query("DELETE FROM payout_batch_wait WHERE merchant_id = $1")
                .bind(merchant.number()),
        )
        .await
        .map(drop)
    }

    async fn only_these_wait(&self, merchants: &[MerchantDue]) -> Result<(), StoreFailed> {
        let merchants: Vec<i64> = merchants.iter().map(|due| due.merchant.number()).collect();
        self.changed(
            sqlx::query("DELETE FROM payout_batch_wait WHERE merchant_id <> ALL($1)")
                .bind(merchants),
        )
        .await
        .map(drop)
    }

    async fn a_merchant_is_held(&self) -> Result<bool, StoreFailed> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM merchant_reconciliation_mismatch \
             WHERE merchant_id IS NOT NULL AND resolved_at IS NULL)",
        )
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)
    }
}

impl PayoutStandings for PgStore {
    async fn payout_standing(
        &self,
        merchant: &MembershipId,
    ) -> Result<PayoutStanding, StoreFailed> {
        let Some(row) = self
            .row(
                sqlx::query(
                    "SELECT wait.reason, wait.since, wait.amount, wait.noted_at \
                     FROM merchant JOIN merchant_admission USING (merchant_id) \
                     LEFT JOIN payout_batch_wait wait USING (merchant_id) \
                     WHERE merchant_id = $1",
                )
                .bind(merchant.number()),
            )
            .await?
        else {
            return Ok(PayoutStanding::NoMerchant);
        };
        let Some(reason) = row.try_get("reason").map_err(failed)? else {
            return Ok(PayoutStanding::WaitsForNothing);
        };
        Ok(PayoutStanding::Waits(PayoutWait {
            reason,
            since: row.try_get("since").map_err(failed)?,
            amount: row.try_get("amount").map_err(failed)?,
            noted_at: row.try_get("noted_at").map_err(failed)?,
        }))
    }
}
