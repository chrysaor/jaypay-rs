use std::collections::BTreeMap;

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
    fn seen(self) -> Result<PaymentSeen, sqlx::Error> {
        let id = self.payment_id;
        let unreadable =
            |what: &str| sqlx::Error::Decode(format!("the payment {id} has {what}").into());
        let status = PaymentStatus::parse(&self.payment_status)
            .ok_or_else(|| unreadable("a status nobody knows"))?;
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
            .ok_or_else(|| unreadable("a price or a fee that cannot be"))?;
        Ok(PaymentSeen { id, status, debit })
    }
}

pub async fn read_after(
    pool: &PgPool,
    after: i64,
    until: i64,
    size: usize,
) -> Result<Vec<PaymentSeen>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(payments_where!(
        "payment_id > $1 AND payment_id <= $2 ORDER BY payment_id LIMIT $3"
    ))
    .bind(after)
    .bind(until)
    .bind(i64::try_from(size).unwrap_or(i64::MAX))
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(Row::seen).collect()
}

pub async fn read_these(
    pool: &PgPool,
    payment_ids: &[i64],
) -> Result<BTreeMap<i64, PaymentSeen>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(payments_where!("payment_id = ANY($1)"))
        .bind(payment_ids)
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|row| Ok((row.payment_id, row.seen()?)))
        .collect()
}
