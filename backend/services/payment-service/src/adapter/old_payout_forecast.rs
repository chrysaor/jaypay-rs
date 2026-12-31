use std::collections::BTreeMap;

use jaypay_business_zone::BusinessZone;
use jaypay_common::paging::{KeyPage, Queued};
use serde::Serialize;
use sqlx::{FromRow, PgPool};

pub const MOST_PAYMENTS_OF_A_BATCH: i64 = 10_000;
pub const DAYS_LOOKED_BACK: i32 = 28;

macro_rules! since {
    () => {
        "(((now() AT TIME ZONE $1)::date - $2::integer)::timestamp AT TIME ZONE $1)"
    };
}

macro_rules! amount {
    () => {
        "(payment.payout - coalesce(payment.refunded_amount, 0) + coalesce(payment.refunded_fee, 0))"
    };
}

const MERCHANTS: &str = concat!(
    "SELECT DISTINCT payment.franchise_id FROM payment \
     WHERE payment.franchise_id > $3 \
       AND (payment.payment_status = 'PAID' \
            OR (payment.payment_status = 'SETTLED' AND payment.approved_at >= ",
    since!(),
    ")) ORDER BY payment.franchise_id LIMIT $4"
);
const WAITING: &str = concat!(
    "SELECT payment.franchise_id AS merchant_id, count(*) AS payments, \
       least(sum(coalesce(payment.payout_owed - payment.payout_offset, ",
    amount!(),
    ")), 9223372036854775807)::bigint AS amount \
     FROM payment WHERE payment.payment_status = 'PAID' AND payment.franchise_id = ANY($1) \
     GROUP BY payment.franchise_id"
);
const BUSIEST: &str = concat!(
    "SELECT DISTINCT ON (merchant_id) merchant_id, payments, amount FROM ( \
       SELECT payment.franchise_id AS merchant_id, count(*) AS payments, \
         least(sum(",
    amount!(),
    "), 9223372036854775807)::bigint AS amount \
       FROM payment \
       WHERE payment.payment_status IN ('PAID', 'SETTLED') AND payment.franchise_id = ANY($3) \
         AND payment.approved_at >= ",
    since!(),
    " GROUP BY payment.franchise_id, (payment.approved_at AT TIME ZONE $1)::date) by_day \
     ORDER BY merchant_id, payments DESC, amount DESC"
);

#[derive(FromRow)]
struct OfAMerchant {
    merchant_id: i64,
    payments: i64,
    amount: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counted {
    pub payments: i64,
    pub amount: i64,
}

impl Counted {
    fn after(self, days: i64, each_day: Counted) -> Counted {
        Counted {
            payments: self
                .payments
                .saturating_add(each_day.payments.saturating_mul(days)),
            amount: self
                .amount
                .saturating_add(each_day.amount.saturating_mul(days)),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForecastOfAMerchant {
    pub merchant_id: String,
    pub waiting: Counted,
    pub busiest_day: Counted,
    pub forecast: Counted,
    pub over_a_batch: bool,
}

impl ForecastOfAMerchant {
    fn of(merchant: i64, waiting: Counted, busiest_day: Counted, days: i64) -> Self {
        let forecast = waiting.after(days, busiest_day);
        Self {
            merchant_id: merchant.to_string(),
            waiting,
            busiest_day,
            forecast,
            over_a_batch: forecast.payments > MOST_PAYMENTS_OF_A_BATCH,
        }
    }
}

#[derive(Clone)]
pub struct OldPayoutForecast {
    pool: PgPool,
    zone: BusinessZone,
}

impl OldPayoutForecast {
    pub fn new(pool: PgPool, zone: BusinessZone) -> Self {
        Self { pool, zone }
    }

    pub async fn page(
        &self,
        page: &KeyPage,
        days: i64,
    ) -> Result<Queued<ForecastOfAMerchant>, sqlx::Error> {
        let mut read = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *read)
            .await?;
        let merchants: Vec<i64> = sqlx::query_scalar(MERCHANTS)
            .bind(self.zone.name())
            .bind(DAYS_LOOKED_BACK)
            .bind(page.after.unwrap_or_default())
            .bind(page.one_more())
            .fetch_all(&mut *read)
            .await?;
        let listed = page.cut(merchants, |merchant| *merchant);
        let waiting: Vec<OfAMerchant> = sqlx::query_as(WAITING)
            .bind(&listed.items)
            .fetch_all(&mut *read)
            .await?;
        let busiest: Vec<OfAMerchant> = sqlx::query_as(BUSIEST)
            .bind(self.zone.name())
            .bind(DAYS_LOOKED_BACK)
            .bind(&listed.items)
            .fetch_all(&mut *read)
            .await?;
        read.commit().await?;
        let counted = |rows: Vec<OfAMerchant>| -> BTreeMap<i64, Counted> {
            rows.into_iter()
                .map(|row| {
                    let counted = Counted {
                        payments: row.payments,
                        amount: row.amount,
                    };
                    (row.merchant_id, counted)
                })
                .collect()
        };
        let (waiting, busiest) = (counted(waiting), counted(busiest));
        Ok(Queued {
            items: listed
                .items
                .iter()
                .map(|merchant| {
                    ForecastOfAMerchant::of(
                        *merchant,
                        waiting.get(merchant).copied().unwrap_or_default(),
                        busiest.get(merchant).copied().unwrap_or_default(),
                        days,
                    )
                })
                .collect(),
            next_after: listed.next_after,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merchant_with_2001_payments_a_day_is_over_a_batch_after_five_days() {
        let a_day = Counted {
            payments: 2001,
            amount: 2001 * 970,
        };

        let forecast = ForecastOfAMerchant::of(7, Counted::default(), a_day, 5);

        assert_eq!(forecast.forecast.payments, 10_005);
        assert!(forecast.over_a_batch);
        assert!(!ForecastOfAMerchant::of(7, Counted::default(), a_day, 4).over_a_batch);
    }

    #[test]
    fn a_forecast_that_does_not_fit_a_number_stays_at_the_largest() {
        let most = Counted {
            payments: i64::MAX,
            amount: i64::MAX,
        };

        assert_eq!(most.after(31, most), most);
    }
}
