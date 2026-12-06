use std::time::Duration;

use jaypay_common::database::{Database, HibernateIds};
use sqlx::{FromRow, migrate::Migrator};
use tracing::error;

use crate::{
    application::{Accounts, Lease, StoreFailed, Taken, Transfers},
    domain::{BankTransfer, RecordedTransfer, RegisteredBankAccount, Registration, TransferStatus},
};

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

#[derive(FromRow)]
struct AccountRow {
    registered_bank_account_id: i64,
    membership_id: Option<String>,
    bank_name: Option<String>,
    bank_account_number: Option<String>,
    linked_status_is_valid: bool,
    aggregate_identifier: Option<String>,
}

impl From<AccountRow> for RegisteredBankAccount {
    fn from(row: AccountRow) -> Self {
        Self {
            registered_bank_account_id: row.registered_bank_account_id,
            membership_id: row.membership_id,
            bank_name: row.bank_name,
            bank_account_number: row.bank_account_number,
            linked_status_is_valid: row.linked_status_is_valid,
            aggregate_identifier: row.aggregate_identifier,
        }
    }
}

#[derive(FromRow)]
struct TransferRow {
    request_id: String,
    from_bank_name: Option<String>,
    from_bank_account_number: Option<String>,
    to_bank_name: Option<String>,
    to_bank_account_number: Option<String>,
    amount: i64,
    status: String,
}

impl TryFrom<TransferRow> for RecordedTransfer {
    type Error = StoreFailed;

    fn try_from(row: TransferRow) -> Result<Self, StoreFailed> {
        let status = TransferStatus::named(&row.status).ok_or_else(|| {
            error!(
                request_id = row.request_id,
                status = row.status,
                "A bank transfer has a status nobody knows"
            );
            StoreFailed
        })?;
        Ok(Self {
            transfer: BankTransfer {
                request_id: row.request_id,
                from_bank_name: row.from_bank_name,
                from_bank_account_number: row.from_bank_account_number,
                to_bank_name: row.to_bank_name,
                to_bank_account_number: row.to_bank_account_number,
                amount: row.amount,
            },
            status,
        })
    }
}

pub struct PgBanking {
    database: Database,
    ids: HibernateIds,
}

impl PgBanking {
    pub fn new(database: Database) -> Self {
        Self {
            database,
            ids: HibernateIds::of("registered_bank_account_seq"),
        }
    }
}

impl Accounts for PgBanking {
    async fn add(&self, registration: &Registration) -> Result<RegisteredBankAccount, StoreFailed> {
        let id = self.ids.next(&self.database).await.map_err(failed)?;
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_as::<_, AccountRow>(
            "INSERT INTO registered_bank_account (registered_bank_account_id, membership_id, bank_name, \
             bank_account_number, linked_status_is_valid, aggregate_identifier) \
             VALUES ($1, $2, $3, $4, $5, gen_random_uuid()::text) \
             RETURNING registered_bank_account_id, membership_id, bank_name, bank_account_number, \
             linked_status_is_valid, aggregate_identifier",
        )
        .bind(id)
        .bind(registration.membership_id.as_deref())
        .bind(registration.bank_name.as_deref())
        .bind(registration.bank_account_number.as_deref())
        .bind(registration.valid)
        .fetch_one(&mut *connection)
        .await
        .map(RegisteredBankAccount::from)
        .map_err(failed)
    }

    async fn latest_of(
        &self,
        membership_id: &str,
    ) -> Result<Option<RegisteredBankAccount>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_as::<_, AccountRow>(
            "SELECT registered_bank_account_id, membership_id, bank_name, bank_account_number, \
             linked_status_is_valid, aggregate_identifier FROM registered_bank_account \
             WHERE membership_id = $1 ORDER BY registered_bank_account_id DESC LIMIT 1",
        )
        .bind(membership_id)
        .fetch_optional(&mut *connection)
        .await
        .map(|row| row.map(RegisteredBankAccount::from))
        .map_err(failed)
    }
}

impl Transfers for PgBanking {
    async fn record(
        &self,
        transfer: &BankTransfer,
        status: TransferStatus,
    ) -> Result<RecordedTransfer, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query(
            "INSERT INTO bank_transfer (request_id, from_bank_name, from_bank_account_number, to_bank_name, \
             to_bank_account_number, amount, status, requested_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, now()) ON CONFLICT (request_id) DO NOTHING",
        )
        .bind(&transfer.request_id)
        .bind(transfer.from_bank_name.as_deref())
        .bind(transfer.from_bank_account_number.as_deref())
        .bind(transfer.to_bank_name.as_deref())
        .bind(transfer.to_bank_account_number.as_deref())
        .bind(transfer.amount)
        .bind(status.name())
        .execute(&mut *connection)
        .await
        .map_err(failed)?;
        sqlx::query_as::<_, TransferRow>(
            "SELECT request_id, from_bank_name, from_bank_account_number, to_bank_name, \
             to_bank_account_number, amount, status FROM bank_transfer WHERE request_id = $1",
        )
        .bind(&transfer.request_id)
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)?
        .try_into()
    }

    async fn take(&self, request_id: &str, lease: Duration) -> Result<Taken, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let until: Option<String> = sqlx::query_scalar(
            "UPDATE bank_transfer SET sending_until = now() + make_interval(secs => $2), \
             asked_at = now(), asks = asks + 1 \
             WHERE request_id = $1 AND status = 'PENDING' \
             AND (sending_until IS NULL OR sending_until <= now()) RETURNING sending_until::text",
        )
        .bind(request_id)
        .bind(lease.as_secs_f64())
        .fetch_optional(&mut *connection)
        .await
        .map_err(failed)?;
        if let Some(until) = until {
            return Ok(Taken::Ours(Lease { until }));
        }
        let status: String =
            sqlx::query_scalar("SELECT status FROM bank_transfer WHERE request_id = $1")
                .bind(request_id)
                .fetch_one(&mut *connection)
                .await
                .map_err(failed)?;
        match TransferStatus::named(&status) {
            Some(TransferStatus::Pending) => Ok(Taken::Theirs),
            Some(status) => Ok(Taken::Settled(status)),
            None => {
                error!(
                    request_id,
                    status, "A bank transfer has a status nobody knows"
                );
                Err(StoreFailed)
            }
        }
    }

    async fn cancel_unasked(&self, request_id: &str) -> Result<TransferStatus, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query(
            "UPDATE bank_transfer SET status = 'CANCELLED' \
             WHERE request_id = $1 AND status = 'PENDING' AND asks = 0 AND sending_until IS NULL",
        )
        .bind(request_id)
        .execute(&mut *connection)
        .await
        .map_err(failed)?;
        let status: String =
            sqlx::query_scalar("SELECT status FROM bank_transfer WHERE request_id = $1")
                .bind(request_id)
                .fetch_one(&mut *connection)
                .await
                .map_err(failed)?;
        TransferStatus::named(&status).ok_or_else(|| {
            error!(
                request_id,
                status, "A bank transfer has a status nobody knows"
            );
            StoreFailed
        })
    }

    async fn settle(&self, request_id: &str, status: TransferStatus) -> Result<(), StoreFailed> {
        sqlx::query(
            "UPDATE bank_transfer SET status = $1, sending_until = NULL \
             WHERE request_id = $2 AND status = 'PENDING'",
        )
        .bind(status.name())
        .bind(request_id)
        .execute(self.database.pool())
        .await
        .map(drop)
        .map_err(failed)
    }

    async fn release(&self, request_id: &str, lease: &Lease) -> Result<(), StoreFailed> {
        sqlx::query(
            "UPDATE bank_transfer SET sending_until = NULL \
             WHERE request_id = $1 AND status = 'PENDING' AND sending_until = $2::timestamptz",
        )
        .bind(request_id)
        .bind(&lease.until)
        .execute(self.database.pool())
        .await
        .map(drop)
        .map_err(failed)
    }
}

fn failed(failure: sqlx::Error) -> StoreFailed {
    error!(error = %failure, "The banking store failed");
    StoreFailed
}
