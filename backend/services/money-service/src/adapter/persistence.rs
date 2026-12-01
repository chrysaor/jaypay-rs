use std::{collections::HashMap, time::SystemTime};

use chrono::{DateTime, Utc};
use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection, Postgres, Transaction, migrate::Migrator};
use tracing::error;

use crate::{
    adapter::recharge::{Recharge, RechargeOrder},
    application::{Books, Store, StoreFailed, Work},
    domain::{
        Account, AccountType, ChangeStatus, ChangeType, Entry, Line, OpenItems, Reconciliation,
        RegisteredAccount, TopUp, Wallet, WalletChange, WalletMismatch,
    },
};

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

pub struct PgMoney {
    database: Database,
    recharge: Recharge,
}

impl PgMoney {
    pub fn new(database: Database, recharge: Recharge) -> Self {
        Self { database, recharge }
    }
}

pub struct PgWork {
    transaction: Transaction<'static, Postgres>,
    recharge: Recharge,
}

#[derive(FromRow)]
struct ChangeRow {
    request_id: String,
    membership_id: i64,
    change_type: String,
    amount: i64,
    status: String,
}

impl TryFrom<ChangeRow> for WalletChange {
    type Error = StoreFailed;

    fn try_from(row: ChangeRow) -> Result<Self, StoreFailed> {
        let (Some(change_type), Some(status)) = (
            ChangeType::named(&row.change_type),
            ChangeStatus::named(&row.status),
        ) else {
            error!(
                request_id = row.request_id,
                change_type = row.change_type,
                status = row.status,
                "A wallet change has a type or a status nobody knows"
            );
            return Err(StoreFailed);
        };
        if row.amount <= 0 {
            error!(
                request_id = row.request_id,
                amount = row.amount,
                "A wallet change has an amount that is not positive"
            );
            return Err(StoreFailed);
        }
        Ok(Self {
            request_id: row.request_id,
            membership_id: row.membership_id.to_string(),
            change_type,
            amount: row.amount,
            status,
        })
    }
}

#[derive(FromRow)]
struct LineRow {
    account_type: String,
    account_owner: String,
    amount: i64,
}

#[derive(FromRow)]
struct WalletRow {
    member_money_id: i64,
    membership_id: i64,
    balance: i64,
}

#[derive(FromRow)]
struct TopUpRow {
    request_id: String,
    amount: i64,
    status: String,
    requested_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct MismatchRow {
    membership_id: String,
    wallet_balance: i64,
    ledger_balance: i64,
    mismatched: i64,
}

fn member_number(membership_id: &str) -> Result<i64, StoreFailed> {
    membership_id.parse().map_err(|_| {
        error!(membership_id, "A membership id is not a number");
        StoreFailed
    })
}

fn account_type(name: &str) -> Result<AccountType, StoreFailed> {
    AccountType::named(name).ok_or_else(|| {
        error!(
            account_type = name,
            "A ledger line names an account type nobody knows"
        );
        StoreFailed
    })
}

impl Store for PgMoney {
    type Work = PgWork;

    async fn begin(&self) -> Result<PgWork, StoreFailed> {
        let transaction = self.database.pool().begin().await.map_err(failed)?;
        Ok(PgWork {
            transaction,
            recharge: self.recharge.clone(),
        })
    }

    async fn wallets(&self, membership_ids: &[String]) -> Result<Vec<Wallet>, StoreFailed> {
        let numbers = membership_ids
            .iter()
            .map(|membership_id| member_number(membership_id))
            .collect::<Result<Vec<_>, _>>()?;
        let rows = sqlx::query_as::<_, WalletRow>(
            "SELECT member_money_id, membership_id, balance FROM wallet \
             WHERE membership_id = ANY($1) ORDER BY member_money_id",
        )
        .bind(numbers)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)?;
        Ok(rows
            .into_iter()
            .map(|row| Wallet {
                member_money_id: row.member_money_id,
                membership_id: row.membership_id,
                balance: row.balance,
            })
            .collect())
    }

    async fn top_ups(&self, membership_id: &str, shown: i64) -> Result<Vec<TopUp>, StoreFailed> {
        let rows = sqlx::query_as::<_, TopUpRow>(
            "SELECT request_id, amount, status, requested_at FROM wallet_change \
             WHERE membership_id = $1 AND change_type = 'INCREASE' AND refunded_request_id IS NULL \
             AND request_id NOT LIKE 'remittance-%' \
             ORDER BY requested_at DESC, request_id LIMIT $2",
        )
        .bind(member_number(membership_id)?)
        .bind(shown)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)?;
        rows.into_iter()
            .map(|row| {
                let status = ChangeStatus::named(&row.status).ok_or_else(|| {
                    error!(
                        request_id = row.request_id,
                        status = row.status,
                        "A wallet change has a status nobody knows"
                    );
                    StoreFailed
                })?;
                Ok(TopUp {
                    request_id: row.request_id,
                    amount: row.amount,
                    status,
                    requested_at: SystemTime::from(row.requested_at),
                })
            })
            .collect()
    }

    async fn reconcile(&self, mismatches_shown: i64) -> Result<Reconciliation, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let debits = sqlx::query_as::<_, (String, i64)>(
            "SELECT account_type, sum(amount)::bigint FROM ledger_line GROUP BY account_type",
        )
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?
        .into_iter()
        .map(|(kind, debit)| Ok((account_type(&kind)?, debit)))
        .collect::<Result<HashMap<_, _>, StoreFailed>>()?;
        let open_items = sqlx::query_as::<_, (String, i64, i64)>(
            "SELECT account_type, count(*), floor(extract(epoch FROM now() - min(opened_at)))::bigint FROM ( \
                 SELECT line.account_type, line.account_owner, min(entry.recorded_at) AS opened_at \
                 FROM ledger_line line JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
                 WHERE line.account_type IN ('DIRECT_TOP_UP_CLEARING', 'BANK_TRANSFER_CLEARING') \
                 GROUP BY line.account_type, line.account_owner HAVING sum(line.amount) <> 0 \
             ) open_items GROUP BY account_type",
        )
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?
        .into_iter()
        .map(|(kind, count, oldest)| {
            Ok((
                account_type(&kind)?,
                OpenItems {
                    count,
                    oldest_age_seconds: Some(oldest),
                },
            ))
        })
        .collect::<Result<HashMap<_, _>, StoreFailed>>()?;
        let mismatches = sqlx::query_as::<_, MismatchRow>(
            "WITH ledger AS ( \
                 SELECT account_owner AS membership_id, -sum(amount) AS balance FROM ledger_line \
                 WHERE account_type = 'WALLET' GROUP BY account_owner \
             ), wallets AS ( \
                 SELECT membership_id::text AS membership_id, balance FROM wallet \
             ) \
             SELECT coalesce(w.membership_id, l.membership_id) AS membership_id, \
                    coalesce(w.balance, 0)::bigint AS wallet_balance, \
                    coalesce(l.balance, 0)::bigint AS ledger_balance, \
                    count(*) OVER () AS mismatched \
             FROM wallets w FULL JOIN ledger l ON l.membership_id = w.membership_id \
             WHERE coalesce(w.balance, 0) <> coalesce(l.balance, 0) \
             ORDER BY 1 \
             LIMIT $1",
        )
        .bind(mismatches_shown)
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?;
        let wallet_balances: i64 =
            sqlx::query_scalar("SELECT coalesce(sum(balance), 0)::bigint FROM wallet")
                .fetch_one(&mut *transaction)
                .await
                .map_err(failed)?;
        let unbalanced_entries: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM (SELECT entry_key FROM ledger_line GROUP BY entry_key HAVING sum(amount) <> 0) unbalanced",
        )
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        let mismatched_wallet_count = mismatches.first().map_or(0, |row| row.mismatched);
        Ok(Reconciliation::of(
            &debits,
            &open_items,
            wallet_balances,
            unbalanced_entries,
            mismatched_wallet_count,
            mismatches
                .into_iter()
                .map(|row| WalletMismatch {
                    membership_id: row.membership_id,
                    wallet_balance: row.wallet_balance,
                    ledger_balance: row.ledger_balance,
                })
                .collect(),
        ))
    }
}

impl Work for PgWork {
    type Books = PgConnection;

    fn books(&mut self) -> &mut PgConnection {
        &mut self.transaction
    }

    async fn start_recharge(
        &mut self,
        recharge: &WalletChange,
        account: &RegisteredAccount,
    ) -> Result<(), StoreFailed> {
        self.recharge
            .start(&mut self.transaction, RechargeOrder::of(recharge, account))
            .await
            .map_err(|failure| {
                error!(error = %failure, "The recharge saga could not start");
                StoreFailed
            })
    }

    async fn commit(self) -> Result<(), StoreFailed> {
        self.transaction.commit().await.map_err(failed)
    }
}

async fn change_by_id(
    connection: &mut PgConnection,
    sql: &'static str,
    request_id: &str,
) -> Result<Option<WalletChange>, StoreFailed> {
    sqlx::query_as::<_, ChangeRow>(sql)
        .bind(request_id)
        .fetch_optional(connection)
        .await
        .map_err(failed)?
        .map(WalletChange::try_from)
        .transpose()
}

impl Books for PgConnection {
    async fn claim(&mut self, pending: &WalletChange) -> Result<Option<WalletChange>, StoreFailed> {
        let claimed = sqlx::query(
            "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
             VALUES ($1, $2, $3, $4, 'PENDING', now()) ON CONFLICT (request_id) DO NOTHING",
        )
        .bind(&pending.request_id)
        .bind(member_number(&pending.membership_id)?)
        .bind(pending.change_type.name())
        .bind(pending.amount)
        .execute(&mut *self)
        .await
        .map_err(failed)?
        .rows_affected();
        if claimed == 1 {
            return Ok(None);
        }
        change_by_id(
            self,
            "SELECT request_id, membership_id, change_type, amount, status FROM wallet_change WHERE request_id = $1",
            &pending.request_id,
        )
        .await
    }

    async fn find_for_update(
        &mut self,
        request_id: &str,
    ) -> Result<Option<WalletChange>, StoreFailed> {
        change_by_id(
            self,
            "SELECT request_id, membership_id, change_type, amount, status FROM wallet_change WHERE request_id = $1 FOR UPDATE",
            request_id,
        )
        .await
    }

    async fn settle(
        &mut self,
        request_id: &str,
        status: ChangeStatus,
    ) -> Result<WalletChange, StoreFailed> {
        sqlx::query_as::<_, ChangeRow>(
            "UPDATE wallet_change SET status = $2 WHERE request_id = $1 \
             RETURNING request_id, membership_id, change_type, amount, status",
        )
        .bind(request_id)
        .bind(status.name())
        .fetch_one(&mut *self)
        .await
        .map_err(failed)?
        .try_into()
    }

    async fn settle_refund(
        &mut self,
        request_id: &str,
        refunded_request_id: &str,
    ) -> Result<WalletChange, StoreFailed> {
        sqlx::query_as::<_, ChangeRow>(
            "UPDATE wallet_change SET status = 'SUCCEEDED', refunded_request_id = $2 \
             WHERE request_id = $1 RETURNING request_id, membership_id, change_type, amount, status",
        )
        .bind(request_id)
        .bind(refunded_request_id)
        .fetch_one(&mut *self)
        .await
        .map_err(failed)?
        .try_into()
    }

    async fn refund_of(
        &mut self,
        refunded_request_id: &str,
    ) -> Result<Option<String>, StoreFailed> {
        sqlx::query_scalar("SELECT request_id FROM wallet_change WHERE refunded_request_id = $1")
            .bind(refunded_request_id)
            .fetch_optional(&mut *self)
            .await
            .map_err(failed)
    }

    async fn increase_balance(
        &mut self,
        membership_id: &str,
        amount: i64,
    ) -> Result<(), StoreFailed> {
        sqlx::query(
            "INSERT INTO wallet (membership_id, balance, aggregate_identifier) VALUES ($1, $2, '') \
             ON CONFLICT (membership_id) DO UPDATE SET balance = wallet.balance + EXCLUDED.balance",
        )
        .bind(member_number(membership_id)?)
        .bind(amount)
        .execute(&mut *self)
        .await
        .map(drop)
        .map_err(failed)
    }

    async fn decrease_balance(
        &mut self,
        membership_id: &str,
        amount: i64,
    ) -> Result<bool, StoreFailed> {
        sqlx::query(
            "UPDATE wallet SET balance = balance - $2 WHERE membership_id = $1 AND balance >= $2",
        )
        .bind(member_number(membership_id)?)
        .bind(amount)
        .execute(&mut *self)
        .await
        .map(|done| done.rows_affected() == 1)
        .map_err(failed)
    }

    async fn open_wallet(&mut self, membership_id: &str) -> Result<(), StoreFailed> {
        sqlx::query(
            "INSERT INTO wallet (membership_id, balance, aggregate_identifier) VALUES ($1, 0, gen_random_uuid()::text) \
             ON CONFLICT (membership_id) DO UPDATE SET aggregate_identifier = EXCLUDED.aggregate_identifier \
             WHERE wallet.aggregate_identifier = ''",
        )
        .bind(member_number(membership_id)?)
        .execute(&mut *self)
        .await
        .map(drop)
        .map_err(failed)
    }

    async fn record(&mut self, entry: &Entry) -> Result<bool, StoreFailed> {
        let claimed = sqlx::query(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now()) \
             ON CONFLICT (entry_key) DO NOTHING",
        )
        .bind(&entry.key)
        .execute(&mut *self)
        .await
        .map_err(failed)?
        .rows_affected();
        if claimed == 0 {
            return Ok(false);
        }
        for line in &entry.lines {
            sqlx::query(
                "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ($1, $2, $3, $4)",
            )
            .bind(&entry.key)
            .bind(line.account.kind.name())
            .bind(&line.account.owner)
            .bind(line.amount)
            .execute(&mut *self)
            .await
            .map_err(failed)?;
        }
        Ok(true)
    }

    async fn find_entry(&mut self, key: &str) -> Result<Option<Entry>, StoreFailed> {
        let rows = sqlx::query_as::<_, LineRow>(
            "SELECT account_type, account_owner, amount FROM ledger_line WHERE entry_key = $1 ORDER BY line_id",
        )
        .bind(key)
        .fetch_all(&mut *self)
        .await
        .map_err(failed)?;
        if rows.is_empty() {
            return Ok(None);
        }
        let lines = rows
            .into_iter()
            .map(|row| {
                Ok(Line {
                    account: Account {
                        kind: account_type(&row.account_type)?,
                        owner: row.account_owner,
                    },
                    amount: row.amount,
                })
            })
            .collect::<Result<Vec<_>, StoreFailed>>()?;
        Entry::found(key, lines).map(Some).ok_or_else(|| {
            error!(
                entry_key = key,
                "A ledger entry does not balance or names an account wrongly"
            );
            StoreFailed
        })
    }
}

fn failed(failure: sqlx::Error) -> StoreFailed {
    error!(error = %failure, "The money store failed");
    StoreFailed
}
