use std::time::Duration;

use jaypay_common::database::Database;
use outlast::inbox::Receipt;
use sqlx::{Connection, migrate::Migrator};
use tracing::{debug, error, info, warn};

use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    application::{
        Applied, ClosedBy, Closing, Evidence, NoAddress, RegionTotals, StoreFailed, Waiting,
        WaitingList,
    },
    domain::Recharge,
};

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

pub const INBOX_CONSUMER: &str = "money-query-service";

pub const TRY_AGAIN_AFTER: Duration = Duration::from_secs(30);
const TRY_AT_LEAST_EVERY_SECONDS: f64 = 3600.0;

pub struct PgRegionTotals {
    database: Database,
    try_again_after: Duration,
}

impl PgRegionTotals {
    pub fn new(database: Database, try_again_after: Duration) -> Self {
        Self {
            database,
            try_again_after,
        }
    }
}

type WaitingRow = (
    Uuid,
    String,
    String,
    i64,
    OffsetDateTime,
    String,
    OffsetDateTime,
    i32,
    Option<OffsetDateTime>,
);

fn waiting(row: WaitingRow) -> Waiting {
    let (
        message_id,
        recharging_request_id,
        membership_id,
        amount,
        recharged_at,
        reason,
        waiting_since,
        tries,
        tried_at,
    ) = row;
    Waiting {
        recharge: Recharge {
            message_id,
            recharging_request_id,
            membership_id,
            amount,
            recharged_at,
        },
        reason,
        waiting_since,
        tries,
        tried_at,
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
        let settled: Option<bool> = sqlx::query_scalar(
            "SELECT added_at IS NOT NULL OR closed_at IS NOT NULL FROM recharge_waiting_for_address \
             WHERE message_id = $1 FOR UPDATE",
        )
        .bind(recharge.message_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        if settled == Some(true) {
            debug!(
                message_id = %recharge.message_id,
                recharging_request_id = recharge.recharging_request_id,
                "A recharge that waited for an address was added or closed before, so it is not added again"
            );
            return Ok(());
        }
        let receipt =
            outlast::inbox::receive(&mut *transaction, INBOX_CONSUMER, recharge.message_id)
                .await
                .map_err(failed)?;
        if receipt == Receipt::AlreadyProcessed {
            sqlx::query(
                "UPDATE recharge_waiting_for_address SET closed_at = now(), closed_by = $2, \
                 closed_code = 'ALREADY_COUNTED', closed_note = 'The region total held this recharge before it was kept' \
                 WHERE message_id = $1",
            )
            .bind(recharge.message_id)
            .bind(INBOX_CONSUMER)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
            transaction.commit().await.map_err(failed)?;
            debug!(
                message_id = %recharge.message_id,
                recharging_request_id = recharge.recharging_request_id,
                "A recharge is already in the region total, so it is not added again"
            );
            return Ok(());
        }
        sqlx::query(
            "UPDATE recharge_waiting_for_address SET added_at = now(), added_to = $2 WHERE message_id = $1",
        )
        .bind(recharge.message_id)
        .bind(address)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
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

    async fn keep(&self, recharge: &Recharge, reason: NoAddress) -> Result<(), StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query(
            "INSERT INTO recharge_waiting_for_address \
             (message_id, recharging_request_id, membership_id, amount, recharged_at, reason) \
             SELECT $1, $2, $3, $4, $5, $6 WHERE NOT EXISTS \
             (SELECT 1 FROM outlast_inbox WHERE consumer = $7 AND message_id = $1) \
             ON CONFLICT (message_id) DO NOTHING",
        )
        .bind(recharge.message_id)
        .bind(&recharge.recharging_request_id)
        .bind(&recharge.membership_id)
        .bind(recharge.amount)
        .bind(recharge.recharged_at)
        .bind(reason.as_str())
        .bind(INBOX_CONSUMER)
        .execute(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn due(&self, at_most: i64) -> Result<Vec<Waiting>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let rows: Vec<WaitingRow> = sqlx::query_as(
            "SELECT message_id, recharging_request_id, membership_id, amount, recharged_at, reason, \
             waiting_since, tries, tried_at FROM recharge_waiting_for_address \
             WHERE added_at IS NULL AND closed_at IS NULL AND (tried_at IS NULL OR tried_at <= now() - \
             make_interval(secs => least($2 * power(2, least(tries, 16)), $3))) \
             ORDER BY tried_at NULLS FIRST, waiting_since LIMIT $1",
        )
        .bind(at_most)
        .bind(self.try_again_after.as_secs_f64())
        .bind(TRY_AT_LEAST_EVERY_SECONDS)
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(rows.into_iter().map(waiting).collect())
    }

    async fn tried(&self, message_id: Uuid, reason: NoAddress) -> Result<(), StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query(
            "UPDATE recharge_waiting_for_address SET tries = tries + 1, tried_at = now(), reason = $2 \
             WHERE message_id = $1 AND added_at IS NULL AND closed_at IS NULL",
        )
        .bind(message_id)
        .bind(reason.as_str())
        .execute(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn waiting(
        &self,
        after: Option<(OffsetDateTime, Uuid)>,
        at_most: i64,
    ) -> Result<WaitingList, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM recharge_waiting_for_address WHERE added_at IS NULL AND closed_at IS NULL",
        )
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)?;
        let rows: Vec<WaitingRow> = sqlx::query_as(
            "SELECT message_id, recharging_request_id, membership_id, amount, recharged_at, reason, \
             waiting_since, tries, tried_at FROM recharge_waiting_for_address \
             WHERE added_at IS NULL AND closed_at IS NULL \
             AND ($1::timestamptz IS NULL OR (waiting_since, message_id) > ($1, $2)) \
             ORDER BY waiting_since, message_id LIMIT $3",
        )
        .bind(after.map(|(since, _)| since))
        .bind(after.map(|(_, id)| id))
        .bind(at_most)
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(WaitingList {
            count,
            oldest: rows.into_iter().map(waiting).collect(),
        })
    }

    async fn close(&self, message_id: Uuid, by: &ClosedBy) -> Result<Closing, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let closed = sqlx::query(
            "UPDATE recharge_waiting_for_address SET closed_at = now(), closed_by = $2, closed_code = $3, \
             closed_note = $4, closed_reference = $5 \
             WHERE message_id = $1 AND added_at IS NULL AND closed_at IS NULL",
        )
        .bind(message_id)
        .bind(&by.staff)
        .bind(&by.code)
        .bind(&by.note)
        .bind(&by.reference)
        .execute(&mut *connection)
        .await
        .map_err(failed)?
        .rows_affected();
        if closed == 1 {
            info!(%message_id, staff = by.staff, code = by.code, "A recharge that waited for an address is closed by a person");
            return Ok(Closing::Closed);
        }
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM recharge_waiting_for_address WHERE message_id = $1)",
        )
        .bind(message_id)
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(if known {
            Closing::NotWaiting
        } else {
            Closing::Unknown
        })
    }

    async fn evidence_of(&self, message_id: Uuid) -> Result<Evidence, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let mut transaction = connection.begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let received: Option<OffsetDateTime> = sqlx::query_scalar(
            "SELECT received_at FROM outlast_inbox WHERE consumer = $1 AND message_id = $2",
        )
        .bind(INBOX_CONSUMER)
        .bind(message_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        type Kept = (Option<String>, Option<String>, Option<String>);
        let kept: Option<Kept> = sqlx::query_as(
            "SELECT added_to, closed_code, closed_reference FROM recharge_waiting_for_address \
             WHERE message_id = $1",
        )
        .bind(message_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        let parked: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM kafka_parked_record WHERE consumer_group = $1 \
             AND ended_at IS NULL AND position(convert_to($2, 'UTF8') IN coalesce(record_value, ''::bytea)) > 0)",
        )
        .bind(INBOX_CONSUMER)
        .bind(message_id.to_string())
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        let applied = match (kept, received) {
            (Some((Some(added_to), _, _)), _) => Applied::WaitingApplied { added_to },
            (Some((None, Some(code), reference)), received) => Applied::Closed {
                code,
                reference,
                corroborated: received.is_some(),
            },
            (Some((None, None, _)), _) => Applied::Waiting,
            (None, Some(at)) => Applied::Applied { at },
            (None, None) => Applied::Unknown,
        };
        Ok(Evidence { applied, parked })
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
