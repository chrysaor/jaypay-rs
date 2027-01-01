use std::{collections::BTreeMap, fmt};

use sqlx::{FromRow, PgPool};

use crate::domain::{
    Currency, PaymentMethod, PaymentStatus, PayoutStatus, Price,
    ledger_check::{Debit, PaymentSeen},
    payout_progress::{LatestBatch, PayoutAmounts, PayoutProgress, PayoutRecords},
};

macro_rules! payments_where {
    ($moved_money:literal, $condition:literal) => {
        concat!(
            "SELECT payment.payment_id, payment.payment_status, payment.request_membership_id::text AS payer, \
             payment.franchise_id::text AS merchant, payment.request_price, payment.fee, \
             payment.payment_method, payment.currency, \
             (payment.payout_started_at IS NOT NULL OR payment.payment_status = 'SETTLED' OR attempts.made) AS payout_started, \
             payment.payout_posted_at IS NOT NULL AS payout_in_the_ledger, \
             coalesce(payment.payout_owed, payment.payout - payment.refunded_amount + payment.refunded_fee)::bigint AS payout_owed, \
             coalesce(payment.payout_offset, 0)::bigint AS payout_offset, \
             payment.payout_fee::bigint AS payout_fee, \
             (attempts.made AND prepared.batch_source IS DISTINCT FROM 'HANDOVER') AS payout_attempted, attempts.paid AS payout_paid, \
             prepared.payment_id IS NOT NULL AS payout_prepared, \
             batches.transaction_number, batches.return_number, \
             batches.batch_id IS NOT NULL AS in_a_batch, \
             coalesce(batches.moved, false) AS batch_moved, \
             (SELECT count(*) FROM payout_batch_payment linked JOIN payout_batch USING (batch_id) \
              WHERE linked.payment_id = payment.payment_id AND payout_batch.outcome = 'MOVED' \
                AND payout_batch.return_number IS NOT NULL \
                AND payout_batch.batch_id IS DISTINCT FROM batches.batch_id) AS sent_before \
             FROM payment LEFT JOIN payout_preparation prepared ON prepared.payment_id = payment.payment_id \
             LEFT JOIN LATERAL (SELECT payout_batch.batch_id, \
                   CASE WHEN payout_batch.outcome = 'MOVED' AND (payout_batch.return_number IS NOT NULL \
                       OR (payment.payment_status = 'SETTLED' AND (payout_batch.settled_at IS NOT NULL \
                           OR payout_batch.settled_to >= payment.payment_id))) \
                     THEN payout_batch.transaction_number END AS transaction_number, \
                   payout_batch.return_number, payout_batch.outcome IS NOT DISTINCT FROM 'MOVED' AS moved \
                 FROM payout_batch_payment linked JOIN payout_batch USING (batch_id) \
                 WHERE linked.payment_id = payment.payment_id \
                   AND (payout_batch.outcome IS NULL OR payout_batch.outcome = 'MOVED') \
                 ORDER BY payout_batch.batch_id DESC LIMIT 1) batches ON true \
             CROSS JOIN LATERAL (SELECT count(*) > 0 AS made, \
                 coalesce(bool_or(old_payout.payout_status = ANY(",
            $moved_money,
            ")), false) AS paid \
                 FROM old_payout WHERE old_payout.payment_id = payment.payment_id) attempts WHERE ",
            $condition
        )
    };
}

fn moved_money() -> Vec<&'static str> {
    PayoutStatus::ALL
        .into_iter()
        .filter(|status| status.moved_money())
        .map(PayoutStatus::as_str)
        .collect()
}

pub type Look = Result<PaymentSeen, Unreadable>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unreadable(pub(super) String);

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(FromRow)]
struct Row {
    payment_id: i64,
    payment_status: String,
    payer: String,
    merchant: String,
    request_price: i64,
    fee: i64,
    payment_method: String,
    currency: String,
    payout_started: bool,
    payout_owed: i64,
    payout_offset: i64,
    payout_fee: Option<i64>,
    payout_attempted: bool,
    payout_paid: bool,
    payout_prepared: bool,
    transaction_number: Option<i64>,
    return_number: Option<i64>,
    sent_before: i64,
    payout_in_the_ledger: bool,
    in_a_batch: bool,
    batch_moved: bool,
}

impl Row {
    fn latest_batch(&self) -> Option<LatestBatch> {
        self.in_a_batch
            .then_some(match (self.transaction_number, self.return_number) {
                (Some(transaction_number), Some(return_number)) => LatestBatch::Returned {
                    transaction_number,
                    return_number,
                },
                (Some(transaction_number), None) => {
                    LatestBatch::SettledThePayment { transaction_number }
                }
                (None, _) if self.batch_moved => LatestBatch::Moved,
                (None, _) => LatestBatch::Open,
            })
    }

    fn payout_records(&self) -> PayoutRecords {
        PayoutRecords {
            started: self.payout_started,
            in_the_ledger: self.payout_in_the_ledger,
            amounts: PayoutAmounts {
                owed: self.payout_owed,
                offset: self.payout_offset,
                fee: self.payout_fee,
            },
            prepared: self.payout_prepared && !self.payout_attempted,
            old_payout_paid: self.payout_paid,
            batch: self.latest_batch(),
            came_back_before: usize::try_from(self.sent_before).unwrap_or(usize::MAX),
        }
    }

    fn look(self) -> (i64, Look) {
        (self.payment_id, self.seen())
    }

    fn seen(self) -> Look {
        let id = self.payment_id;
        let payout_records = self.payout_records();
        let not_known = |what: &str, value: &str| {
            Unreadable(format!(
                "the payment {id} has the {what} {value:?}, which this build does not know"
            ))
        };
        let status = PaymentStatus::parse(&self.payment_status)
            .ok_or_else(|| not_known("status", &self.payment_status))?;
        PaymentMethod::parse(&self.payment_method)
            .ok_or_else(|| not_known("method", &self.payment_method))?;
        let currency =
            Currency::parse(&self.currency).ok_or_else(|| not_known("currency", &self.currency))?;
        let debit = Price::new(self.request_price)
            .and_then(|price| {
                Debit::new(
                    self.payer,
                    self.merchant,
                    price,
                    self.fee,
                    currency.as_str().to_owned(),
                )
            })
            .ok_or_else(|| {
                Unreadable(format!(
                    "the payment {id} has the price {} and the fee {}, which cannot be",
                    self.request_price, self.fee
                ))
            })?;
        Ok(PaymentSeen {
            id,
            status,
            debit,
            payout: PayoutProgress::read(status, &payout_records),
        })
    }
}

pub const A_PAGE: &str = payments_where!(
    "$4",
    "payment.payment_id > $1 AND payment.payment_id <= $2 ORDER BY payment.payment_id LIMIT $3"
);

pub const THESE: &str = payments_where!("$2", "payment.payment_id = ANY($1)");

pub async fn read_after(
    pool: &PgPool,
    after: i64,
    until: i64,
    size: usize,
) -> Result<Vec<(i64, Look)>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(A_PAGE)
        .bind(after)
        .bind(until)
        .bind(i64::try_from(size).unwrap_or(i64::MAX))
        .bind(moved_money())
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(Row::look).collect())
}

pub async fn read_these(
    pool: &PgPool,
    payment_ids: &[i64],
) -> Result<BTreeMap<i64, Look>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(THESE)
        .bind(payment_ids)
        .bind(moved_money())
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(Row::look).collect())
}
