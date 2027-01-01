use std::collections::BTreeMap;

use sqlx::{FromRow, PgPool};

use super::payment_reads::Unreadable;
use crate::domain::{
    Currency, Price, RefundStatus,
    refund_check::{PaymentTerms, RefundNamed, RefundSeen, RefundTerms},
};

macro_rules! refunds_where {
    ($condition:literal) => {
        concat!(
            "SELECT refund.refund_id, refund.payment_id, refund.refund_status, refund.payer_id::text AS payer, \
             refund.merchant_id::text AS merchant, refund.amount, refund.fee_back, refund.ledger_entry_key, \
             refund.after_payout, refund.asked_after_payout, refund.ledger_attempts, \
             payment.request_price, payment.fee, payment.currency \
             FROM refund JOIN payment USING (payment_id) WHERE ",
            $condition
        )
    };
}

pub type RefundLook = Result<RefundSeen, Unreadable>;

#[derive(FromRow)]
struct Row {
    refund_id: i64,
    payment_id: i64,
    refund_status: String,
    payer: String,
    merchant: String,
    amount: i64,
    fee_back: i64,
    ledger_entry_key: Option<String>,
    after_payout: bool,
    asked_after_payout: Option<bool>,
    ledger_attempts: i32,
    request_price: i64,
    fee: i64,
    currency: String,
}

impl Row {
    fn look(self) -> (RefundNamed, RefundLook) {
        let named = RefundNamed {
            payment_id: self.payment_id,
            refund_id: self.refund_id,
        };
        (named, self.seen(named))
    }

    fn seen(self, named: RefundNamed) -> RefundLook {
        let id = named.refund_id;
        let status = RefundStatus::parse(&self.refund_status).ok_or_else(|| {
            Unreadable(format!(
                "the refund {id} has the status {:?}, which this build does not know",
                self.refund_status
            ))
        })?;
        let currency = Currency::parse(&self.currency).ok_or_else(|| {
            Unreadable(format!(
                "the payment {} of the refund {id} has the currency {:?}, which this build does not know",
                named.payment_id, self.currency
            ))
        })?;
        let terms = RefundTerms::new(
            self.payer,
            self.merchant,
            self.amount,
            self.fee_back,
            currency.as_str().to_owned(),
        )
        .ok_or_else(|| {
            Unreadable(format!(
                "the refund {id} has the amount {} and the fee {}, which cannot be",
                self.amount, self.fee_back
            ))
        })?;
        let price = Price::new(self.request_price).ok_or_else(|| {
            Unreadable(format!(
                "the payment {} of the refund {id} has the price {}, which cannot be",
                named.payment_id, self.request_price
            ))
        })?;
        Ok(RefundSeen {
            named,
            status,
            terms,
            entry_key: self.ledger_entry_key,
            after_payout: self.after_payout,
            asked_after_payout: self.asked_after_payout,
            ledger_attempts: self.ledger_attempts,
            payment: PaymentTerms {
                price,
                fee: self.fee,
            },
        })
    }
}

pub async fn read_refunds_after(
    pool: &PgPool,
    after: i64,
    until: i64,
    size: usize,
) -> Result<Vec<(RefundNamed, RefundLook)>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(refunds_where!(
        "refund_id > $1 AND refund_id <= $2 ORDER BY refund_id LIMIT $3"
    ))
    .bind(after)
    .bind(until)
    .bind(i64::try_from(size).unwrap_or(i64::MAX))
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Row::look).collect())
}

pub async fn read_these_refunds(
    pool: &PgPool,
    refund_ids: &[i64],
) -> Result<BTreeMap<RefundNamed, RefundLook>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(refunds_where!("refund_id = ANY($1)"))
        .bind(refund_ids)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(Row::look).collect())
}
