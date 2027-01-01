use jaypay_business_zone::{BusinessZone, banking_day_after};
use payment_service::application::SettlementRun;
use sqlx::PgPool;
use time::Date;

use super::{Payment, Unleased};

const RUNS_UNTIL_A_BATCH_SETTLED: usize = 4;

pub fn tokyo() -> BusinessZone {
    BusinessZone::named("Asia/Tokyo").unwrap()
}

pub async fn clock_moves(pool: &PgPool) {
    let moves: bool = sqlx::query_scalar("SELECT to_regclass('public.moved_clock') IS NOT NULL")
        .fetch_one(pool)
        .await
        .unwrap();
    if !moves {
        sqlx::raw_sql(include_str!(
            "../../../banking-service/tests/support/moved_clock.sql"
        ))
        .execute(pool)
        .await
        .unwrap();
    }
}

impl Payment {
    pub async fn today(&self) -> Date {
        sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Asia/Tokyo')::date")
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn the_next_payout_day_begins(&self) -> Date {
        let day = banking_day_after(self.today().await, 1).unwrap();
        sqlx::query(
            "UPDATE public.moved_clock \
             SET by = (($1::date + time '10:00') AT TIME ZONE 'Asia/Tokyo') - pg_catalog.clock_timestamp()",
        )
        .bind(day)
        .execute(self.database.pool())
        .await
        .unwrap();
        if let Some(money) = &self.money {
            money.shows(day).await;
        }
        day
    }

    pub async fn run_the_batches(&self) -> SettlementRun {
        let run = self
            .settlement
            .pay_merchants_by_batch(&tokyo(), &Unleased)
            .await
            .unwrap();
        if self.jaypay.is_beside_the_ledger() {
            self.money().posts_the_batches().await;
        }
        run
    }

    pub async fn settle(&self) {
        self.the_next_payout_day_begins().await;
        self.settle_today().await;
    }

    pub async fn settle_today(&self) -> SettlementRun {
        let first = self.run_the_batches().await;
        for _ in 0..RUNS_UNTIL_A_BATCH_SETTLED {
            self.run_the_batches().await;
        }
        first
    }

    pub async fn watch(&self) {
        payment_service::watch_what_is_unpaid_once(&self.settlement, &self.gauges).await;
    }

    pub async fn settle_once(&self) {
        self.settle().await;
        self.watch().await;
    }

    pub async fn batch_of(&self, payment: i64) -> String {
        sqlx::query_scalar(
            "SELECT batch_id::text FROM payout_batch_payment WHERE payment_id = $1 \
             ORDER BY batch_id DESC LIMIT 1",
        )
        .bind(payment)
        .fetch_one(self.database.pool())
        .await
        .unwrap()
    }
}
