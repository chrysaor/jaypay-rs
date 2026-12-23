use std::{collections::BTreeMap, fmt};

use sqlx::{FromRow, PgPool};

use crate::domain::{
    PaymentStatus, Price,
    ledger_check::{CURRENCY, Debit, PaymentSeen},
};

macro_rules! payments_where {
    ($condition:literal) => {
        concat!(
            "SELECT payment_id, payment_status, request_membership_id::text AS payer, \
             franchise_id::text AS merchant, request_price, fee FROM payment WHERE ",
            $condition
        )
    };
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
}

impl Row {
    fn look(self) -> (i64, Look) {
        let id = self.payment_id;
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
        let look = status.and_then(|status| debit.map(|debit| PaymentSeen { id, status, debit }));
        (id, look)
    }
}

pub async fn read_after(
    pool: &PgPool,
    after: i64,
    until: i64,
    size: usize,
) -> Result<Vec<(i64, Look)>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(payments_where!(
        "payment_id > $1 AND payment_id <= $2 ORDER BY payment_id LIMIT $3"
    ))
    .bind(after)
    .bind(until)
    .bind(i64::try_from(size).unwrap_or(i64::MAX))
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Row::look).collect())
}

pub async fn read_these(
    pool: &PgPool,
    payment_ids: &[i64],
) -> Result<BTreeMap<i64, Look>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(payments_where!("payment_id = ANY($1)"))
        .bind(payment_ids)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(Row::look).collect())
}
