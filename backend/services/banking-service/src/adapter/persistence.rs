use std::time::Duration;

use jaypay_common::database::{Database, HibernateIds};
use sqlx::{FromRow, migrate::Migrator};
use time::OffsetDateTime;
use tracing::error;

use crate::{
    application::{Accounts, Lease, StoreFailed, Taken, Transfers},
    domain::{
        AccountChange, BankTransfer, ChangedBy, RecordedTransfer, RegisteredBankAccount,
        Registration, TransferStatus,
    },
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
struct ChangeRow {
    change_id: i64,
    changed_by: String,
    staff: Option<String>,
    reason_code: Option<String>,
    reason: Option<String>,
    reference: Option<String>,
    service: Option<String>,
    changed_at: OffsetDateTime,
    before_id: Option<i64>,
    before_bank_name: Option<String>,
    before_bank_account_number: Option<String>,
    before_valid: Option<bool>,
    before_aggregate: Option<String>,
    after_id: i64,
    after_membership_id: Option<String>,
    after_bank_name: Option<String>,
    after_bank_account_number: Option<String>,
    after_valid: bool,
    after_aggregate: Option<String>,
}

impl From<ChangeRow> for AccountChange {
    fn from(row: ChangeRow) -> Self {
        let before = row.before_id.map(|id| RegisteredBankAccount {
            registered_bank_account_id: id,
            membership_id: row.after_membership_id.clone(),
            bank_name: row.before_bank_name,
            bank_account_number: row.before_bank_account_number,
            linked_status_is_valid: row.before_valid.unwrap_or(false),
            aggregate_identifier: row.before_aggregate,
        });
        Self {
            id: row.change_id,
            before,
            after: RegisteredBankAccount {
                registered_bank_account_id: row.after_id,
                membership_id: row.after_membership_id,
                bank_name: row.after_bank_name,
                bank_account_number: row.after_bank_account_number,
                linked_status_is_valid: row.after_valid,
                aggregate_identifier: row.after_aggregate,
            },
            changed_by: row.changed_by,
            staff: row.staff,
            reason_code: row.reason_code,
            reason: row.reason,
            reference: row.reference,
            service: row.service,
            changed_at: row.changed_at,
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
    async fn add(
        &self,
        registration: &Registration,
        by: &ChangedBy,
    ) -> Result<RegisteredBankAccount, StoreFailed> {
        let id = self.ids.next(&self.database).await.map_err(failed)?;
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(coalesce($1, ''), 292))")
            .bind(registration.membership_id.as_deref())
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let account = sqlx::query_as::<_, AccountRow>(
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
        .fetch_one(&mut *transaction)
        .await
        .map(RegisteredBankAccount::from)
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO bank_account_change \
             (membership_id, account_before, account_after, changed_by, staff, reason_code, reason, reference, service) \
             SELECT $1, (SELECT max(registered_bank_account_id) FROM registered_bank_account \
             WHERE membership_id IS NOT DISTINCT FROM $1 AND registered_bank_account_id <> $2), \
             $2, $3, $4, $5, $6, $7, $8",
        )
        .bind(registration.membership_id.as_deref())
        .bind(account.registered_bank_account_id)
        .bind(by.kind())
        .bind(by.staff())
        .bind(by.reason_code())
        .bind(by.reason())
        .bind(by.reference())
        .bind(by.service())
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(account)
    }

    async fn changes_of(
        &self,
        membership_id: &str,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<AccountChange>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_as::<_, ChangeRow>(
            "SELECT change.change_id, change.changed_by, change.staff, change.reason_code, change.reason, \
             change.reference, change.service, change.changed_at, \
             earlier.registered_bank_account_id AS before_id, earlier.bank_name AS before_bank_name, \
             earlier.bank_account_number AS before_bank_account_number, \
             earlier.linked_status_is_valid AS before_valid, earlier.aggregate_identifier AS before_aggregate, \
             later.registered_bank_account_id AS after_id, later.membership_id AS after_membership_id, \
             later.bank_name AS after_bank_name, later.bank_account_number AS after_bank_account_number, \
             later.linked_status_is_valid AS after_valid, later.aggregate_identifier AS after_aggregate \
             FROM bank_account_change change \
             JOIN registered_bank_account later ON later.registered_bank_account_id = change.account_after \
             LEFT JOIN registered_bank_account earlier ON earlier.registered_bank_account_id = change.account_before \
             WHERE change.membership_id = $1 AND ($2::bigint IS NULL OR change.change_id < $2) \
             ORDER BY change.change_id DESC LIMIT $3",
        )
        .bind(membership_id)
        .bind(before)
        .bind(limit)
        .fetch_all(&mut *connection)
        .await
        .map(|rows| rows.into_iter().map(AccountChange::from).collect())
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
