use durably::inbox::Receipt;
use jaypay_common::database::Database;
use sqlx::{Connection, migrate::Migrator};
use tracing::{debug, error, info, warn};

use crate::{
    application::{RegionTotals, StoreFailed},
    domain::Recharge,
};

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

pub const INBOX_CONSUMER: &str = "money-query-service";

pub struct PgRegionTotals {
    database: Database,
}

impl PgRegionTotals {
    pub fn new(database: Database) -> Self {
        Self { database }
    }
}

fn failed(failure: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&failure);
    let refused = failure
        .as_database_error()
        .and_then(|database| database.code())
        .is_some_and(|code| code.starts_with("22") || code.starts_with("23"));
    if refused {
        error!(error = %failure, "PostgreSQL refused a region total");
        StoreFailed::Invalid
    } else {
        warn!(error = %failure, "The region totals failed");
        StoreFailed::Unavailable
    }
}

impl RegionTotals for PgRegionTotals {
    async fn add(&self, recharge: &Recharge, address: &str) -> Result<(), StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let mut transaction = connection.begin().await.map_err(failed)?;
        let receipt =
            durably::inbox::receive(&mut *transaction, INBOX_CONSUMER, recharge.message_id)
                .await
                .map_err(failed)?;
        if receipt == Receipt::AlreadyProcessed {
            debug!(
                message_id = %recharge.message_id,
                recharging_request_id = recharge.recharging_request_id,
                "A recharge is already in the region total, so it is not added again"
            );
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO region_total (address, balance, updated_at) VALUES ($1, $2, now()) \
             ON CONFLICT (address) DO UPDATE SET balance = region_total.balance + excluded.balance, \
             updated_at = excluded.updated_at",
        )
        .bind(address)
        .bind(recharge.amount)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO region_daily_total (address, day, balance, updated_at) VALUES ($1, $2, $3, now()) \
             ON CONFLICT (address, day) DO UPDATE SET balance = region_daily_total.balance + excluded.balance, \
             updated_at = excluded.updated_at",
        )
        .bind(address)
        .bind(recharge.day())
        .bind(recharge.amount)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        info!(
            message_id = %recharge.message_id,
            recharging_request_id = recharge.recharging_request_id,
            amount = recharge.amount,
            "A recharge is added to the region total"
        );
        Ok(())
    }

    async fn total_at(&self, address: &str) -> Result<i64, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let total: Option<i64> =
            sqlx::query_scalar("SELECT balance FROM region_total WHERE address = $1")
                .bind(address)
                .fetch_optional(&mut *connection)
                .await
                .map_err(failed)?;
        Ok(total.unwrap_or(0))
    }
}
