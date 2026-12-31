use std::time::Duration;

use jaypay_common::{
    database::{Database, HibernateIds},
    metrics::Gauge,
};
use sqlx::{FromRow, migrate::Migrator};
use time::OffsetDateTime;
use tracing::{error, warn};

use super::old_payout_sender;
use crate::{
    COMPANY_BANK_ACCOUNT_NUMBER,
    application::{
        Accounts, Admission, KeptOfTheOldSender, Lease, NotSent, StoreFailed, Taken, Transfers,
    },
    domain::{
        AccountChange, AccountOfNow, BankDecision, BankLookup, BankTransfer, ChangedBy, ClosedBy,
        Closing, FailureReason, OldSenderClosure, RecordedTransfer, Refusal, RefusalCode,
        Registered, RegisteredBankAccount, Registration, Settlement, StaffReason, TransferStatus,
    },
};

const LONGEST_REFUSAL_MESSAGE: usize = 255;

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
    #[sqlx(default)]
    change_id: Option<i64>,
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
            change_id: row.change_id,
        }
    }
}

#[derive(FromRow)]
struct SettlementRow {
    request_id: String,
    status: String,
    bank_decision: Option<String>,
    money_moved: Option<bool>,
    failure_reason: Option<String>,
    refusal_code: Option<String>,
    refusal_message: Option<String>,
}

fn unknown(request_id: &str, column: &str, value: &str) -> StoreFailed {
    error!(
        request_id,
        column, value, "A bank transfer holds a value nobody knows"
    );
    StoreFailed
}

impl TryFrom<SettlementRow> for Settlement {
    type Error = StoreFailed;

    fn try_from(row: SettlementRow) -> Result<Self, StoreFailed> {
        let request_id = row.request_id.as_str();
        let status = TransferStatus::named(&row.status)
            .ok_or_else(|| unknown(request_id, "status", &row.status))?;
        let failure = row
            .failure_reason
            .map(|reason| {
                FailureReason::named(&reason)
                    .ok_or_else(|| unknown(request_id, "failure_reason", &reason))
            })
            .transpose()?;
        let decision = match row.bank_decision.as_deref() {
            None => None,
            Some("ACCEPTED") => Some(BankDecision::Accepted),
            Some("REFUSED") => {
                let code = row.refusal_code.unwrap_or_default();
                Some(BankDecision::Refused(Refusal {
                    code: RefusalCode::named(&code)
                        .ok_or_else(|| unknown(request_id, "refusal_code", &code))?,
                    message: row.refusal_message.unwrap_or_default(),
                }))
            }
            Some(other) => return Err(unknown(request_id, "bank_decision", other)),
        };
        Ok(Self {
            status,
            decision,
            money_moved: row.money_moved,
            failure,
        })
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
    service_proof: Option<String>,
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
            change_id: None,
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
                change_id: None,
            },
            changed_by: row.changed_by,
            staff: row.staff,
            reason_code: row.reason_code,
            reason: row.reason,
            reference: row.reference,
            service: row.service,
            service_proof: row.service_proof,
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
    #[sqlx(flatten)]
    settlement: SettlementRow,
}

impl TryFrom<TransferRow> for RecordedTransfer {
    type Error = StoreFailed;

    fn try_from(row: TransferRow) -> Result<Self, StoreFailed> {
        Ok(Self {
            settlement: row.settlement.try_into()?,
            transfer: BankTransfer {
                request_id: row.request_id,
                from_bank_name: row.from_bank_name,
                from_bank_account_number: row.from_bank_account_number,
                to_bank_name: row.to_bank_name,
                to_bank_account_number: row.to_bank_account_number,
                amount: row.amount,
            },
        })
    }
}

fn refusal_message(refusal: &Refusal) -> String {
    refusal
        .message
        .chars()
        .take(LONGEST_REFUSAL_MESSAGE)
        .collect()
}

pub struct PgBanking {
    database: Database,
    ids: HibernateIds,
    refused_but_moved: Gauge,
}

impl PgBanking {
    pub fn new(database: Database, refused_but_moved: Gauge) -> Self {
        Self {
            database,
            ids: HibernateIds::of("registered_bank_account_seq"),
            refused_but_moved,
        }
    }

    async fn settlement_of(
        &self,
        connection: &mut sqlx::PgConnection,
        request_id: &str,
    ) -> Result<Option<Settlement>, StoreFailed> {
        sqlx::query_as::<_, SettlementRow>(
            "SELECT request_id, status, bank_decision, money_moved, failure_reason, refusal_code, \
             refusal_message FROM bank_transfer WHERE request_id = $1",
        )
        .bind(request_id)
        .fetch_optional(connection)
        .await
        .map_err(failed)?
        .map(Settlement::try_from)
        .transpose()
    }
}

fn taken(settlement: Settlement) -> Taken {
    if settlement.is_final() {
        Taken::Settled(settlement)
    } else {
        Taken::Theirs
    }
}

macro_rules! current_account {
    () => {
        "SELECT registered_bank_account_id, membership_id, bank_name, bank_account_number, \
         linked_status_is_valid, aggregate_identifier, \
         (SELECT change_id FROM bank_account_change \
             WHERE membership_id = $1 ORDER BY change_id DESC LIMIT 1) AS change_id \
         FROM registered_bank_account \
         WHERE registered_bank_account_id = (SELECT account_after FROM bank_account_change \
             WHERE membership_id = $1 ORDER BY change_id DESC LIMIT 1) \
           AND linked_status_is_valid AND bank_account_number <> $2"
    };
}
pub(super) use current_account;

impl Accounts for PgBanking {
    async fn add(
        &self,
        registration: &Registration,
        by: &ChangedBy,
    ) -> Result<Registered, StoreFailed> {
        let mut id = self.ids.next(&self.database).await.map_err(failed)?;
        let member = registration.membership_id.as_deref();
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(coalesce($1, ''), 292))")
            .bind(member)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let change_id: Option<i64> = sqlx::query_scalar(
            "SELECT change_id FROM bank_account_change WHERE membership_id = $1 \
             ORDER BY change_id DESC LIMIT 1",
        )
        .bind(member)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        let current = sqlx::query_as::<_, AccountRow>(current_account!())
            .bind(member)
            .bind(COMPANY_BANK_ACCOUNT_NUMBER)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(failed)?
            .map(RegisteredBankAccount::from);
        if let Some(same) = current.as_ref().filter(|now| registration.names(now)) {
            return Ok(Registered::Current(same.clone()));
        }
        if change_id != registration.seen_change {
            return Ok(Registered::ChangedMeanwhile(AccountOfNow {
                change_id,
                account: current,
            }));
        }
        let greatest: Option<i64> = sqlx::query_scalar(
            "SELECT max(registered_bank_account_id) FROM registered_bank_account WHERE membership_id = $1",
        )
        .bind(member)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        while greatest.is_some_and(|greatest| id <= greatest) {
            id = sqlx::query_scalar("SELECT nextval('registered_bank_account_seq')")
                .fetch_one(&mut *transaction)
                .await
                .map_err(failed)?;
        }
        let account = sqlx::query_as::<_, AccountRow>(
            "INSERT INTO registered_bank_account (registered_bank_account_id, membership_id, bank_name, \
             bank_account_number, linked_status_is_valid, aggregate_identifier) \
             VALUES ($1, $2, $3, $4, true, gen_random_uuid()::text) \
             RETURNING registered_bank_account_id, membership_id, bank_name, bank_account_number, \
             linked_status_is_valid, aggregate_identifier",
        )
        .bind(id)
        .bind(member)
        .bind(registration.bank_name.as_deref())
        .bind(registration.bank_account_number.as_deref())
        .fetch_one(&mut *transaction)
        .await
        .map(RegisteredBankAccount::from)
        .map_err(failed)?;
        let change_id: i64 = sqlx::query_scalar(
            "INSERT INTO bank_account_change \
             (membership_id, account_before, account_after, changed_by, staff, reason_code, reason, reference, service, \
             service_proof, changed_at) \
             SELECT $1, (SELECT account_after FROM bank_account_change \
             WHERE membership_id = $1 ORDER BY change_id DESC LIMIT 1), \
             $2, $3, $4, $5, $6, $7, $8, $9, clock_timestamp() RETURNING change_id",
        )
        .bind(member)
        .bind(account.registered_bank_account_id)
        .bind(by.kind())
        .bind(by.staff())
        .bind(by.reason_code())
        .bind(by.reason())
        .bind(by.reference())
        .bind(by.service())
        .bind(by.service_proof())
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(Registered::Current(RegisteredBankAccount {
            change_id: Some(change_id),
            ..account
        }))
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
             change.reference, change.service, change.service_proof, change.changed_at, \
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

    async fn current_of(
        &self,
        membership_id: &str,
    ) -> Result<Option<RegisteredBankAccount>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_as::<_, AccountRow>(current_account!())
            .bind(membership_id)
            .bind(COMPANY_BANK_ACCOUNT_NUMBER)
            .fetch_optional(&mut *connection)
            .await
            .map(|row| row.map(RegisteredBankAccount::from))
            .map_err(failed)
    }
}

pub(super) async fn lock_request(
    database: &Database,
    key: &str,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, sqlx::Error> {
    let mut tx = database.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(731, hashtext($1))")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

impl PgBanking {
    async fn kept(
        &self,
        connection: &mut sqlx::PgConnection,
        request_id: &str,
    ) -> Result<bool, StoreFailed> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $1)")
            .bind(request_id)
            .fetch_one(connection)
            .await
            .map_err(failed)
    }

    async fn transfer_request(
        &self,
        key: &str,
    ) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, StoreFailed> {
        let mut tx = lock_request(&self.database, key).await.map_err(failed)?;
        let reserved: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM payout_batch_attempt WHERE attempt_key = $1)",
        )
        .bind(key)
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        if reserved {
            error!("A payout attempt holds the transfer request");
            return Err(StoreFailed);
        }
        Ok(tx)
    }
}

async fn require_approval(
    connection: &mut sqlx::PgConnection,
    transfer: &BankTransfer,
    require_admission: bool,
) -> Result<(), StoreFailed> {
    let approved = sqlx::query_scalar::<_, bool>(
        "SELECT true FROM approved_remittance a WHERE a.request_id = $1 \
         AND source_bank = $2 AND source_account = $3 AND destination_bank = $4 \
         AND destination_account = $5 AND amount = $6 \
         AND (NOT $7 OR EXISTS (SELECT 1 FROM admitted_remittance WHERE request_id = a.request_id)) \
         FOR SHARE",
    )
    .bind(&transfer.request_id)
    .bind(transfer.from_bank_name.as_deref())
    .bind(transfer.from_bank_account_number.as_deref())
    .bind(transfer.to_bank_name.as_deref())
    .bind(transfer.to_bank_account_number.as_deref())
    .bind(transfer.amount)
    .bind(require_admission)
    .fetch_optional(connection)
    .await
    .map_err(failed)?;
    approved.map(|_| ()).ok_or(StoreFailed)
}

async fn admit_remittance(
    connection: &mut sqlx::PgConnection,
    transfer: &BankTransfer,
    remittance_id: uuid::Uuid,
) -> Result<(), StoreFailed> {
    sqlx::query(
        "INSERT INTO approved_remittance (remittance_id, source_bank, source_account, \
         destination_bank, destination_account, amount) \
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (remittance_id) DO NOTHING",
    )
    .bind(remittance_id)
    .bind(transfer.from_bank_name.as_deref())
    .bind(transfer.from_bank_account_number.as_deref())
    .bind(transfer.to_bank_name.as_deref())
    .bind(transfer.to_bank_account_number.as_deref())
    .bind(transfer.amount)
    .execute(&mut *connection)
    .await
    .map_err(failed)?;
    require_approval(connection, transfer, false).await?;
    sqlx::query("INSERT INTO admitted_remittance (request_id) VALUES ($1)")
        .bind(&transfer.request_id)
        .execute(connection)
        .await
        .map_err(failed)?;
    Ok(())
}

impl PgBanking {
    async fn take_lease(
        &self,
        connection: &mut sqlx::PgConnection,
        request_id: &str,
        lease: Duration,
    ) -> Result<Taken, StoreFailed> {
        let until: Option<String> = sqlx::query_scalar(
            "UPDATE bank_transfer SET sending_until = now() + make_interval(secs => $2), \
             asked_at = now(), asks = asks + 1 \
             WHERE request_id = $1 AND status = 'PENDING' AND closed_as_not_paid_at IS NULL \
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
        let settlement = self
            .settlement_of(connection, request_id)
            .await?
            .ok_or_else(|| {
                error!(request_id, "A bank transfer to send has no row");
                StoreFailed
            })?;
        let closed: bool = sqlx::query_scalar(
            "SELECT closed_as_not_paid_at IS NOT NULL FROM bank_transfer WHERE request_id = $1",
        )
        .bind(request_id)
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(if closed {
            Taken::Settled(settlement)
        } else {
            taken(settlement)
        })
    }
}

impl Transfers for PgBanking {
    async fn record(
        &self,
        transfer: &BankTransfer,
        status: TransferStatus,
        admission: Admission,
    ) -> Result<RecordedTransfer, NotSent> {
        let mut connection = self.transfer_request(&transfer.request_id).await?;
        if old_payout_sender::closed_to(&mut connection, transfer)
            .await
            .map_err(failed)?
            && !self.kept(&mut connection, &transfer.request_id).await?
        {
            old_payout_sender::refused(&mut connection, &transfer.request_id)
                .await
                .map_err(failed)?;
            connection.commit().await.map_err(failed)?;
            warn!(
                request_id = transfer.request_id,
                "a payout of the old sender was not recorded, because the old sender is closed"
            );
            return Err(NotSent::OldPayoutSenderClosed);
        }
        let inserted = sqlx::query(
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
        match (admission, inserted.rows_affected()) {
            (Admission::Standard, _) => {}
            (Admission::ProvenRemittance(id), 1) => {
                admit_remittance(&mut connection, transfer, id).await?;
            }
            (_, 0) => require_approval(&mut connection, transfer, true).await?,
            _ => return Err(NotSent::StoreFailed),
        }
        let row = sqlx::query_as::<_, TransferRow>(
            "SELECT request_id, from_bank_name, from_bank_account_number, to_bank_name, \
             to_bank_account_number, amount, status, bank_decision, money_moved, failure_reason, \
             refusal_code, refusal_message FROM bank_transfer WHERE request_id = $1",
        )
        .bind(&transfer.request_id)
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)?;
        connection.commit().await.map_err(failed)?;
        Ok(row.try_into()?)
    }

    async fn take(
        &self,
        transfer: &BankTransfer,
        lease: Duration,
        admission: Admission,
    ) -> Result<Taken, StoreFailed> {
        if admission == Admission::Standard {
            let mut connection = self.database.acquire().await.map_err(failed)?;
            return self
                .take_lease(&mut connection, &transfer.request_id, lease)
                .await;
        }
        let mut tx = self.database.begin().await.map_err(failed)?;
        require_approval(&mut tx, transfer, true).await?;
        let taken = self
            .take_lease(&mut tx, &transfer.request_id, lease)
            .await?;
        tx.commit().await.map_err(failed)?;
        Ok(taken)
    }

    async fn hold(&self, request_id: &str, lease: Duration) -> Result<Option<Taken>, StoreFailed> {
        let mut connection = self.transfer_request(request_id).await?;
        let until: Option<String> = sqlx::query_scalar(
            "UPDATE bank_transfer SET sending_until = now() + make_interval(secs => $2) \
             WHERE request_id = $1 AND status = 'PENDING' \
             AND (sending_until IS NULL OR sending_until <= now()) RETURNING sending_until::text",
        )
        .bind(request_id)
        .bind(lease.as_secs_f64())
        .fetch_optional(&mut *connection)
        .await
        .map_err(failed)?;
        let taken = match until {
            Some(until) => Some(Taken::Ours(Lease { until })),
            None => self
                .settlement_of(&mut connection, request_id)
                .await?
                .map(taken),
        };
        connection.commit().await.map_err(failed)?;
        Ok(taken)
    }

    async fn note_inquiry(
        &self,
        request_id: &str,
        lease: &Lease,
        lookup: &BankLookup,
        settlement: &Settlement,
    ) -> Result<bool, StoreFailed> {
        let refusal = settlement.refusal();
        sqlx::query(
            "UPDATE bank_transfer SET status = $3, bank_decision = $4, money_moved = $5, \
             failure_reason = $6, refusal_code = $7, refusal_message = $8, \
             inquired_at = now(), inquiry_answer = $9, sending_until = NULL \
             WHERE request_id = $1 AND status = 'PENDING' AND sending_until = $2::timestamptz",
        )
        .bind(request_id)
        .bind(&lease.until)
        .bind(settlement.status.name())
        .bind(settlement.decision.as_ref().map(BankDecision::name))
        .bind(settlement.money_moved)
        .bind(settlement.failure.map(FailureReason::name))
        .bind(refusal.map(|refusal| refusal.code.name()))
        .bind(refusal.map(refusal_message))
        .bind(lookup.name())
        .execute(self.database.pool())
        .await
        .map(|done| done.rows_affected() == 1)
        .map_err(failed)
    }

    async fn recount_refused_but_moved(&self) -> Result<i64, StoreFailed> {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM bank_transfer WHERE status = 'REFUSED_BUT_MOVED'",
        )
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)?;
        self.refused_but_moved.set(count);
        Ok(count)
    }

    async fn close(
        &self,
        request_id: &str,
        closing: Closing,
        by: &ClosedBy,
    ) -> Result<TransferStatus, StoreFailed> {
        let mut transaction = self.transfer_request(request_id).await?;
        sqlx::query(
            "INSERT INTO bank_transfer (request_id, amount, status, requested_at) \
             VALUES ($1, 0, 'CANCELLED', now()) ON CONFLICT (request_id) DO NOTHING",
        )
        .bind(request_id)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "UPDATE bank_transfer SET status = 'CANCELLED' \
             WHERE request_id = $1 AND status = 'PENDING' AND asks = 0 \
             AND (sending_until IS NULL OR sending_until <= now())",
        )
        .bind(request_id)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "UPDATE bank_transfer SET closed_as_not_paid_at = coalesce(closed_as_not_paid_at, now()) \
             WHERE request_id = $1 AND status = 'PENDING' AND $2",
        )
        .bind(request_id)
        .bind(closing == Closing::CloseAsNotPaid)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO bank_transfer_closing \
             (request_id, action, transfer_status, changed_by, staff, reason_code, reason, reference, service, \
             service_proof) \
             SELECT $1, $2, status, $3, $4, $5, $6, $7, $8, $9 FROM bank_transfer WHERE request_id = $1 \
             ON CONFLICT (request_id, action) DO NOTHING",
        )
        .bind(request_id)
        .bind(closing.name())
        .bind(by.kind())
        .bind(by.staff.as_ref().map(|staff| staff.staff.as_str()))
        .bind(by.reason_code())
        .bind(by.reason())
        .bind(by.staff.as_ref().and_then(|staff| staff.reference.as_deref()))
        .bind(&by.service)
        .bind(by.proof)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let status: String =
            sqlx::query_scalar("SELECT status FROM bank_transfer WHERE request_id = $1")
                .bind(request_id)
                .fetch_one(&mut *transaction)
                .await
                .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        TransferStatus::named(&status).ok_or_else(|| {
            error!(
                request_id,
                status, "A bank transfer has a status nobody knows"
            );
            StoreFailed
        })
    }

    async fn settle(&self, request_id: &str, settlement: &Settlement) -> Result<(), StoreFailed> {
        let refusal = settlement.refusal();
        sqlx::query(
            "UPDATE bank_transfer SET status = $1, bank_decision = $3, money_moved = $4, \
             failure_reason = $5, refusal_code = $6, refusal_message = $7, sending_until = NULL \
             WHERE request_id = $2 AND status = 'PENDING'",
        )
        .bind(settlement.status.name())
        .bind(request_id)
        .bind(settlement.decision.as_ref().map(BankDecision::name))
        .bind(settlement.money_moved)
        .bind(settlement.failure.map(FailureReason::name))
        .bind(refusal.map(|refusal| refusal.code.name()))
        .bind(refusal.map(refusal_message))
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

    async fn close_the_old_sender(
        &self,
        by: &StaffReason,
        service: &str,
    ) -> Result<OldSenderClosure, StoreFailed> {
        old_payout_sender::close(&self.database, by, service)
            .await
            .map_err(failed)?;
        old_payout_sender::kept(&self.database)
            .await
            .map_err(failed)?
            .ok_or(StoreFailed)
    }

    async fn closure_of_the_old_sender(&self) -> Result<Option<OldSenderClosure>, StoreFailed> {
        old_payout_sender::kept(&self.database)
            .await
            .map_err(failed)
    }

    async fn kept_of_the_old_sender(
        &self,
        request_ids: &[String],
    ) -> Result<KeptOfTheOldSender, StoreFailed> {
        let mut read = self.database.begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *read)
            .await
            .map_err(failed)?;
        let closed = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM old_payout_sender_closure)")
            .fetch_one(&mut *read)
            .await
            .map_err(failed)?;
        let kept: Vec<(String, String)> = sqlx::query_as(
            "SELECT request_id, status FROM bank_transfer WHERE request_id = ANY($1)",
        )
        .bind(request_ids)
        .fetch_all(&mut *read)
        .await
        .map_err(failed)?;
        read.commit().await.map_err(failed)?;
        let transfers = kept
            .into_iter()
            .map(|(request_id, status)| {
                TransferStatus::named(&status)
                    .ok_or_else(|| unknown(&request_id, "status", &status))
                    .map(|status| (request_id, status))
            })
            .collect::<Result<_, _>>()?;
        Ok(KeptOfTheOldSender { closed, transfers })
    }

    async fn amount_of(&self, request_id: &str) -> Result<Option<i64>, StoreFailed> {
        sqlx::query_scalar("SELECT amount FROM bank_transfer WHERE request_id = $1")
            .bind(request_id)
            .fetch_optional(self.database.pool())
            .await
            .map_err(failed)
    }

    async fn cancel_unsent(&self, request_id: &str) -> Result<bool, StoreFailed> {
        let cancelled = sqlx::query(
            "UPDATE bank_transfer SET status = 'CANCELLED' \
             WHERE request_id = $1 AND status = 'PENDING' AND asks = 0 \
             AND (sending_until IS NULL OR sending_until <= now())",
        )
        .bind(request_id)
        .execute(self.database.pool())
        .await
        .map_err(failed)?;
        Ok(cancelled.rows_affected() > 0)
    }
}

fn failed(failure: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&failure);
    error!(error = %failure, "The banking store failed");
    StoreFailed
}
