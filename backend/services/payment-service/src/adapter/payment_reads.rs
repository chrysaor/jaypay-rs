use std::{collections::BTreeMap, fmt};

use sqlx::{FromRow, PgPool};

use crate::domain::{
    PaymentStatus, PayoutStatus, Price,
    ledger_check::{CURRENCY, Debit, PaymentSeen},
    payout_check::{PayoutSeen, Prepared, Recorded, Transfer},
};

macro_rules! payments_where {
    ($moved_money:literal, $condition:literal) => {
        concat!(
            "SELECT payment.payment_id, payment.payment_status, payment.request_membership_id::text AS payer, \
             payment.franchise_id::text AS merchant, payment.request_price, payment.fee, \
             (payment.payout_started_at IS NOT NULL OR payment.payment_status = 'SETTLED' OR attempts.made) AS payout_started, \
             (payment.payout_posted_at IS NOT NULL OR payment.payment_status = 'SETTLED') AS payout_recorded, \
             coalesce(payment.payout_owed, payment.payout - payment.refunded_amount + payment.refunded_fee)::bigint AS payout_owed, \
             coalesce(payment.payout_offset, 0)::bigint AS payout_offset, \
             payment.payout_fee::bigint AS payout_fee, \
             (attempts.made AND handed.payment_id IS NULL) AS payout_attempted, attempts.paid AS payout_paid, \
             prepared.payment_id IS NOT NULL AS payout_prepared, \
             batches.transaction_number, batches.return_number, \
             (SELECT count(*) FROM payout_batch_payment linked JOIN payout_batch USING (batch_id) \
              WHERE linked.payment_id = payment.payment_id AND payout_batch.outcome = 'MOVED' \
                AND payout_batch.return_number IS NOT NULL \
                AND payout_batch.batch_id IS DISTINCT FROM batches.batch_id) AS sent_before \
             FROM payment LEFT JOIN payout_preparation prepared ON prepared.payment_id = payment.payment_id \
             LEFT JOIN old_payout_handover handed ON handed.payment_id = payment.payment_id \
               AND handed.handed_over_at IS NOT NULL \
             LEFT JOIN LATERAL (SELECT payout_batch.batch_id, \
                   CASE WHEN payout_batch.outcome = 'MOVED' AND (payout_batch.return_number IS NOT NULL \
                       OR (payment.payment_status = 'SETTLED' AND (payout_batch.settled_at IS NOT NULL \
                           OR payout_batch.settled_to >= payment.payment_id))) \
                     THEN payout_batch.transaction_number END AS transaction_number, \
                   payout_batch.return_number \
                 FROM payout_batch_payment linked JOIN payout_batch USING (batch_id) \
                 WHERE linked.payment_id = payment.payment_id \
                   AND (payout_batch.outcome IS NULL OR payout_batch.outcome = 'MOVED') \
                 ORDER BY payout_batch.batch_id DESC LIMIT 1) batches ON true \
             CROSS JOIN LATERAL (SELECT count(*) > 0 AS made, \
                 coalesce(bool_or(payout.payout_status = ANY(",
            $moved_money,
            ")), false) AS paid \
                 FROM payout_payment JOIN payout ON payout.payout_id = payout_payment.payout_id \
                 WHERE payout_payment.payment_id = payment.payment_id) attempts WHERE ",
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
    payout_started: bool,
    payout_recorded: bool,
    payout_owed: i64,
    payout_offset: i64,
    payout_fee: Option<i64>,
    payout_attempted: bool,
    payout_paid: bool,
    payout_prepared: bool,
    transaction_number: Option<i64>,
    return_number: Option<i64>,
    sent_before: i64,
}

impl Row {
    fn transfer(&self) -> Transfer {
        if self.payout_attempted || !self.payout_prepared {
            return Transfer::ByAttempts {
                paid: self.payout_paid,
            };
        }
        Transfer::Prepared(match (self.transaction_number, self.return_number) {
            (None, _) => Prepared::Waiting,
            (Some(transaction_number), None) => Prepared::Moved { transaction_number },
            (Some(transaction_number), Some(return_number)) => Prepared::Returned {
                transaction_number,
                return_number,
            },
        })
    }

    fn payout(&self) -> PayoutSeen {
        match (self.payout_started, self.payout_recorded) {
            (false, _) => PayoutSeen::NotStarted,
            (true, false) => PayoutSeen::Quoted,
            (true, true) => PayoutSeen::Recorded(Recorded {
                owed: self.payout_owed,
                offset: self.payout_offset,
                fee: self.payout_fee,
                transfer: self.transfer(),
                sent_before: usize::try_from(self.sent_before).unwrap_or(usize::MAX),
            }),
        }
    }

    fn look(self) -> (i64, Look) {
        let id = self.payment_id;
        let payout = self.payout();
        let status = PaymentStatus::parse(&self.payment_status).ok_or_else(|| {
            Unreadable(format!(
                "the payment {id} has the status {:?}, which this build does not know",
                self.payment_status
            ))
        });
        let debit = Price::new(self.request_price)
            .and_then(|price| {
                Debit::new(
                    self.payer,
                    self.merchant,
                    price,
                    self.fee,
                    CURRENCY.to_owned(),
                )
            })
            .ok_or_else(|| {
                Unreadable(format!(
                    "the payment {id} has the price {} and the fee {}, which cannot be",
                    self.request_price, self.fee
                ))
            });
        let look = status.and_then(|status| {
            debit.map(|debit| PaymentSeen {
                id,
                status,
                debit,
                payout,
            })
        });
        (id, look)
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
