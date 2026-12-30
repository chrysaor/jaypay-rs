use std::collections::BTreeMap;

use jaypay_common::paging::{KeyPage, Queued};
use serde::Serialize;
use sqlx::{FromRow, PgPool};

use crate::domain::{LastPayout, PayoutStatus, old_payout::OldPayout};

macro_rules! of_the_old_sender {
    () => {
        "NOT EXISTS (SELECT 1 FROM payout_preparation prepared WHERE prepared.payment_id = payment.payment_id) \
         AND ((payment.payment_status = 'PAID' AND payment.payout_owed IS NOT NULL) \
              OR EXISTS (SELECT 1 FROM payout_payment tried JOIN payout ON payout.payout_id = tried.payout_id \
                         WHERE tried.payment_id = payment.payment_id \
                           AND (payout.payout_status <> ALL($1) \
                                OR (payout.closed_without_the_bank AND payout.bank_answered_after_close_at IS NULL \
                                    AND payout.payout_status = 'CLOSED_AS_NOT_PAID'))))"
    };
}

const MERCHANTS: &str = concat!(
    "SELECT DISTINCT payment.franchise_id FROM payment WHERE ",
    of_the_old_sender!(),
    " AND payment.franchise_id > $2 ORDER BY payment.franchise_id LIMIT $3"
);
const PAYMENTS: &str = concat!(
    "SELECT merchant_id, statuses, silent, count(*) AS payments, \
       least(sum(amount), 9223372036854775807)::bigint AS amount FROM ( \
     SELECT payment.franchise_id AS merchant_id, \
       coalesce(payment.payout_owed - payment.payout_offset, 0) AS amount, \
       coalesce(array_agg(payout.payout_status ORDER BY tried.attempt) \
                  FILTER (WHERE tried.payment_id IS NOT NULL), '{}') AS statuses, \
       coalesce(array_agg(payout.closed_without_the_bank AND payout.bank_answered_after_close_at IS NULL \
                          ORDER BY tried.attempt) \
                  FILTER (WHERE tried.payment_id IS NOT NULL), '{}') AS silent \
     FROM payment \
     LEFT JOIN payout_payment tried ON tried.payment_id = payment.payment_id \
     LEFT JOIN payout ON payout.payout_id = tried.payout_id \
     WHERE ",
    of_the_old_sender!(),
    " AND payment.franchise_id = ANY($2) GROUP BY payment.payment_id) tried \
     GROUP BY merchant_id, statuses, silent"
);

#[derive(FromRow)]
struct Tried {
    merchant_id: i64,
    payments: i64,
    amount: i64,
    statuses: Vec<String>,
    silent: Vec<bool>,
}

impl Tried {
    fn judged(&self) -> OldPayout {
        let attempts: Vec<Option<LastPayout>> = self
            .statuses
            .iter()
            .zip(&self.silent)
            .map(|(status, silent)| {
                PayoutStatus::parse(status).map(|status| LastPayout {
                    status,
                    bank_silent_since_close: *silent && status == PayoutStatus::ClosedAsNotPaid,
                })
            })
            .collect();
        OldPayout::judged(&attempts)
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Counted {
    pub payments: i64,
    pub amount: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OldPayoutsOfAMerchant {
    pub merchant_id: String,
    pub stops_the_cutover: bool,
    pub payments: BTreeMap<&'static str, Counted>,
}

#[derive(Clone)]
pub struct OldPayoutPreview {
    pool: PgPool,
}

impl OldPayoutPreview {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn page(&self, page: &KeyPage) -> Result<Queued<OldPayoutsOfAMerchant>, sqlx::Error> {
        let proved: Vec<&str> = PayoutStatus::ALL
            .into_iter()
            .filter(|status| {
                !OldPayout::judged(&[Some(LastPayout {
                    status: *status,
                    bank_silent_since_close: false,
                })])
                .stops_the_cutover()
            })
            .map(PayoutStatus::as_str)
            .collect();
        let mut read = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *read)
            .await?;
        let merchants: Vec<i64> = sqlx::query_scalar(MERCHANTS)
            .bind(&proved)
            .bind(page.after.unwrap_or_default())
            .bind(page.one_more())
            .fetch_all(&mut *read)
            .await?;
        let listed = page.cut(merchants, |merchant| *merchant);
        let mut counted: BTreeMap<i64, BTreeMap<OldPayout, Counted>> = listed
            .items
            .iter()
            .map(|merchant| (*merchant, BTreeMap::new()))
            .collect();
        let alike: Vec<Tried> = sqlx::query_as(PAYMENTS)
            .bind(&proved)
            .bind(&listed.items)
            .fetch_all(&mut *read)
            .await?;
        for tried in &alike {
            let of = counted
                .entry(tried.merchant_id)
                .or_default()
                .entry(tried.judged())
                .or_default();
            of.payments = of.payments.saturating_add(tried.payments);
            of.amount = of.amount.saturating_add(tried.amount);
        }
        read.commit().await?;
        Ok(Queued {
            items: counted
                .into_iter()
                .map(|(merchant, payments)| OldPayoutsOfAMerchant {
                    merchant_id: merchant.to_string(),
                    stops_the_cutover: payments.keys().any(|verdict| verdict.stops_the_cutover()),
                    payments: payments
                        .into_iter()
                        .map(|(verdict, counted)| (verdict.name(), counted))
                        .collect(),
                })
                .collect(),
            next_after: listed.next_after,
        })
    }
}
