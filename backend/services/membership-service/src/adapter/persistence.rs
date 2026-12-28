use std::time::Duration;

use jaypay_common::database::{Database, HibernateIds};
use sqlx::{FromRow, PgConnection, migrate::Migrator};
use time::OffsetDateTime;
use tracing::error;

use crate::{
    application::{Members, StoreFailed},
    domain::{
        AccountAction, AccountCheck, ChangedBy, Field, FieldChange, Membership, MembershipId,
        PageRequest, PendingAccount, RecordedChange, StoredMember,
    },
};

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

macro_rules! select_where {
    ($condition:literal) => {
        concat!(
            "SELECT membership_id, name, email, address, is_valid, is_corp FROM membership WHERE ",
            $condition
        )
    };
}

macro_rules! pending_where {
    ($condition:literal) => {
        concat!(
            "SELECT membership_id, name, email, address, is_valid, is_corp, account_pending_since \
             FROM membership WHERE ",
            $condition
        )
    };
}

#[derive(FromRow)]
struct PendingRow {
    #[sqlx(flatten)]
    member: Row,
    account_pending_since: OffsetDateTime,
}

#[derive(FromRow)]
struct Row {
    membership_id: i64,
    name: Option<String>,
    email: Option<String>,
    address: Option<String>,
    is_valid: bool,
    is_corp: bool,
}

impl From<Row> for Membership {
    fn from(row: Row) -> Self {
        Self {
            id: MembershipId::new(row.membership_id),
            name: row.name,
            email: row.email,
            address: row.address,
            valid: row.is_valid,
            corp: row.is_corp,
        }
    }
}

pub struct PgMembers {
    database: Database,
    ids: HibernateIds,
}

impl PgMembers {
    pub fn new(database: Database) -> Self {
        Self {
            database,
            ids: HibernateIds::of("membership_seq"),
        }
    }

    async fn pending_where(
        &self,
        query: PendingQuery<'_>,
    ) -> Result<Vec<(Membership, OffsetDateTime)>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let rows = query.fetch_all(&mut *connection).await.map_err(failed)?;
        Ok(rows
            .into_iter()
            .map(|row| (Membership::from(row.member), row.account_pending_since))
            .collect())
    }

    async fn members(&self, query: SqlQuery<'_>) -> Result<Vec<Membership>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let rows = query.fetch_all(&mut *connection).await.map_err(failed)?;
        Ok(rows.into_iter().map(Membership::from).collect())
    }
}

#[derive(FromRow)]
struct ChangeRow {
    change_id: i64,
    field: String,
    value_before: Option<String>,
    value_after: Option<String>,
    changed_by: String,
    staff: Option<String>,
    reason_code: Option<String>,
    reason: Option<String>,
    reference: Option<String>,
    service: Option<String>,
    service_proof: Option<String>,
    changed_at: OffsetDateTime,
}

pub(super) async fn record(
    connection: &mut PgConnection,
    id: MembershipId,
    changes: &[FieldChange],
    by: &ChangedBy,
) -> Result<(), StoreFailed> {
    if changes.is_empty() {
        return Ok(());
    }
    let fields: Vec<&str> = changes.iter().map(|change| change.field.as_str()).collect();
    let before: Vec<Option<String>> = changes.iter().map(|change| change.before.clone()).collect();
    let after: Vec<Option<String>> = changes.iter().map(|change| change.after.clone()).collect();
    sqlx::query(
        "INSERT INTO membership_change \
         (membership_id, field, value_before, value_after, changed_by, staff, reason_code, reason, reference, service, \
         service_proof) \
         SELECT $1, field, value_before, value_after, $5, $6, $7, $8, $9, $10, $11 \
         FROM unnest($2::text[], $3::text[], $4::text[]) WITH ORDINALITY \
         AS change(field, value_before, value_after, position) ORDER BY position",
    )
    .bind(id.number())
    .bind(fields)
    .bind(before)
    .bind(after)
    .bind(by.kind())
    .bind(by.staff())
    .bind(by.reason_code())
    .bind(by.reason())
    .bind(by.reference())
    .bind(by.service())
    .bind(by.service_proof())
    .execute(connection)
    .await
    .map_err(failed)?;
    Ok(())
}

async fn act(
    connection: &mut PgConnection,
    id: MembershipId,
    action: AccountAction,
    check: AccountCheck,
    by: &ChangedBy,
) -> Result<(), StoreFailed> {
    sqlx::query(
        "INSERT INTO member_account_action \
         (membership_id, action, outcome, acted_by, staff, reason_code, reason, reference) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id.number())
    .bind(action.as_str())
    .bind(check.as_str())
    .bind(by.kind())
    .bind(by.staff())
    .bind(by.reason_code())
    .bind(by.reason())
    .bind(by.reference())
    .execute(connection)
    .await
    .map_err(failed)?;
    Ok(())
}

type SqlQuery<'q> = sqlx::query::QueryAs<'q, sqlx::Postgres, Row, sqlx::postgres::PgArguments>;

type PendingQuery<'q> =
    sqlx::query::QueryAs<'q, sqlx::Postgres, PendingRow, sqlx::postgres::PgArguments>;

fn like_literal(text: &str) -> String {
    text.replace('!', "!!")
        .replace('%', "!%")
        .replace('_', "!_")
}

impl Members for PgMembers {
    async fn add(
        &self,
        member: &StoredMember,
        changes: &[FieldChange],
        by: &ChangedBy,
    ) -> Result<(MembershipId, OffsetDateTime), StoreFailed> {
        let id = MembershipId::new(self.ids.next(&self.database).await.map_err(failed)?);
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let since: OffsetDateTime = sqlx::query_scalar(
            "INSERT INTO membership (membership_id, name, email, address, is_valid, is_corp, \
             account_state, account_pending_since) \
             VALUES ($1, $2, $3, $4, $5, $6, 'PENDING', now()) RETURNING account_pending_since",
        )
        .bind(id.number())
        .bind(&member.name)
        .bind(&member.sealed_email)
        .bind(&member.address)
        .bind(member.valid)
        .bind(member.corp)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        record(&mut transaction, id, changes, by).await?;
        transaction.commit().await.map_err(failed)?;
        Ok((id, since))
    }

    async fn remove(
        &self,
        id: MembershipId,
        since: OffsetDateTime,
        changes: &[FieldChange],
        by: &ChangedBy,
    ) -> Result<(), StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let removed = sqlx::query(
            "DELETE FROM membership WHERE membership_id = $1 \
             AND account_state = 'PENDING' AND account_pending_since = $2",
        )
        .bind(id.number())
        .bind(since)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        if removed.rows_affected() > 0 {
            record(&mut transaction, id, changes, by).await?;
        }
        transaction.commit().await.map_err(failed)?;
        Ok(())
    }

    async fn find(&self, id: MembershipId) -> Result<Option<Membership>, StoreFailed> {
        let found = self
            .members(sqlx::query_as(select_where!("membership_id = $1")).bind(id.number()))
            .await?;
        Ok(found.into_iter().next())
    }

    async fn change<C>(
        &self,
        id: MembershipId,
        member: &StoredMember,
        changes_from: C,
        by: &ChangedBy,
    ) -> Result<Option<bool>, StoreFailed>
    where
        C: FnOnce(&Membership) -> Vec<FieldChange> + Send,
    {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(before) = sqlx::query_as::<_, Row>(select_where!("membership_id = $1 FOR UPDATE"))
            .bind(id.number())
            .fetch_optional(&mut *transaction)
            .await
            .map_err(failed)?
        else {
            return Ok(None);
        };
        let valid = before.is_valid;
        let changes = changes_from(&Membership::from(before));
        sqlx::query(
            "UPDATE membership SET name = $2, email = $3, address = $4, is_corp = $5 \
             WHERE membership_id = $1",
        )
        .bind(id.number())
        .bind(&member.name)
        .bind(&member.sealed_email)
        .bind(&member.address)
        .bind(member.corp)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        record(&mut transaction, id, &changes, by).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(valid))
    }

    async fn make_valid(
        &self,
        id: MembershipId,
        change: &FieldChange,
        by: &ChangedBy,
    ) -> Result<bool, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(valid) = sqlx::query_scalar::<_, bool>(
            "SELECT is_valid FROM membership WHERE membership_id = $1 FOR UPDATE",
        )
        .bind(id.number())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(false);
        };
        if !valid {
            sqlx::query("UPDATE membership SET is_valid = true WHERE membership_id = $1")
                .bind(id.number())
                .execute(&mut *transaction)
                .await
                .map_err(failed)?;
            record(&mut transaction, id, std::slice::from_ref(change), by).await?;
            transaction.commit().await.map_err(failed)?;
        }
        Ok(true)
    }

    async fn changes_of(
        &self,
        id: MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<RecordedChange>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let rows: Vec<ChangeRow> = sqlx::query_as(
            "SELECT change_id, field, value_before, value_after, changed_by, staff, reason_code, reason, reference, service, service_proof, \
             changed_at FROM membership_change WHERE membership_id = $1 AND ($2::bigint IS NULL OR change_id < $2) \
             ORDER BY change_id DESC LIMIT $3",
        )
        .bind(id.number())
        .bind(before)
        .bind(limit)
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?;
        rows.into_iter()
            .map(|row| {
                let field = Field::parse(&row.field).ok_or(StoreFailed)?;
                Ok(RecordedChange {
                    id: row.change_id,
                    change: FieldChange {
                        field,
                        before: row.value_before,
                        after: row.value_after,
                    },
                    changed_by: row.changed_by,
                    staff: row.staff,
                    reason_code: row.reason_code,
                    reason: row.reason,
                    reference: row.reference,
                    service: row.service,
                    service_proof: row.service_proof,
                    changed_at: row.changed_at,
                })
            })
            .collect()
    }

    async fn at_address(&self, address: &str) -> Result<Vec<Membership>, StoreFailed> {
        self.members(sqlx::query_as(select_where!("address = $1")).bind(address))
            .await
    }

    async fn merchants_named(
        &self,
        name: Option<&str>,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<Membership>, StoreFailed> {
        let pattern = name.map(|name| format!("%{}%", like_literal(name)));
        self.members(
            sqlx::query_as(select_where!(
                "is_corp AND is_valid AND ($1::text IS NULL OR lower(name) LIKE $1 ESCAPE '!') \
                 AND ($2::bigint IS NULL OR membership_id < $2) ORDER BY membership_id DESC LIMIT $3"
            ))
            .bind(pattern)
            .bind(before)
            .bind(limit),
        )
        .await
    }

    async fn merchants_with(&self, ids: &[MembershipId]) -> Result<Vec<Membership>, StoreFailed> {
        let numbers: Vec<i64> = ids.iter().map(|id| id.number()).collect();
        self.members(
            sqlx::query_as(select_where!(
                "is_corp AND is_valid AND membership_id = ANY($1) ORDER BY membership_id DESC"
            ))
            .bind(numbers),
        )
        .await
    }

    async fn named_like(
        &self,
        name: &str,
        page: PageRequest,
    ) -> Result<(Vec<Membership>, i64), StoreFailed> {
        let pattern = (!name.is_empty()).then(|| format!("%{}%", like_literal(name)));
        let members = self
            .members(
                sqlx::query_as(select_where!(
                    "($1::text IS NULL OR lower(name) LIKE $1 ESCAPE '!') ORDER BY membership_id DESC LIMIT $2 OFFSET $3"
                ))
                .bind(pattern.clone())
                .bind(i64::from(page.size))
                .bind(page.offset()),
            )
            .await?;
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let total = sqlx::query_scalar(
            "SELECT count(*) FROM membership WHERE ($1::text IS NULL OR lower(name) LIKE $1 ESCAPE '!')",
        )
        .bind(pattern)
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)?;
        Ok((members, total))
    }

    async fn account_made(&self, id: MembershipId) -> Result<(), StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query(
            "UPDATE membership SET account_state = 'CREATED' \
             WHERE membership_id = $1 AND account_state = 'PENDING'",
        )
        .bind(id.number())
        .execute(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn pending(
        &self,
        id: MembershipId,
    ) -> Result<Option<(Membership, OffsetDateTime)>, StoreFailed> {
        let found = self
            .pending_where(
                sqlx::query_as(pending_where!(
                    "membership_id = $1 AND account_state = 'PENDING'"
                ))
                .bind(id.number()),
            )
            .await?;
        Ok(found.into_iter().next())
    }

    async fn pending_members(&self) -> Result<Vec<(Membership, OffsetDateTime)>, StoreFailed> {
        self.pending_where(sqlx::query_as(pending_where!(
            "account_state = 'PENDING' ORDER BY account_pending_since, membership_id"
        )))
        .await
    }

    async fn resume<C>(
        &self,
        id: MembershipId,
        since: OffsetDateTime,
        member: &StoredMember,
        changes_from: C,
        by: &ChangedBy,
    ) -> Result<Option<OffsetDateTime>, StoreFailed>
    where
        C: FnOnce(&Membership) -> Vec<FieldChange> + Send,
    {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(before) = sqlx::query_as::<_, Row>(select_where!(
            "membership_id = $1 AND account_state = 'PENDING' AND account_pending_since = $2 FOR UPDATE"
        ))
        .bind(id.number())
        .bind(since)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let changes = changes_from(&Membership::from(before));
        let resumed: OffsetDateTime = sqlx::query_scalar(
            "UPDATE membership SET name = $2, email = $3, address = $4, is_corp = $5, \
             account_checks = 0, account_pending_since = clock_timestamp() \
             WHERE membership_id = $1 RETURNING account_pending_since",
        )
        .bind(id.number())
        .bind(&member.name)
        .bind(&member.sealed_email)
        .bind(&member.address)
        .bind(member.corp)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        record(&mut transaction, id, &changes, by).await?;
        act(
            &mut transaction,
            id,
            AccountAction::SignUpAgain,
            AccountCheck::Resumed,
            by,
        )
        .await?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(resumed))
    }

    async fn pending_accounts(&self) -> Result<Vec<PendingAccount>, StoreFailed> {
        self.pending_accounts_after(None, i64::MAX).await
    }

    async fn pending_accounts_after(
        &self,
        after: Option<(OffsetDateTime, MembershipId)>,
        limit: i64,
    ) -> Result<Vec<PendingAccount>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let rows: Vec<(i64, Option<String>, OffsetDateTime, i32)> = sqlx::query_as(
            "SELECT membership_id, name, account_pending_since, account_checks FROM membership \
             WHERE account_state = 'PENDING' \
             AND ($1::timestamptz IS NULL OR (account_pending_since, membership_id) > ($1, $2)) \
             ORDER BY account_pending_since, membership_id LIMIT $3",
        )
        .bind(after.map(|(since, _)| since))
        .bind(after.map(|(_, id)| id.number()))
        .bind(limit)
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(rows
            .into_iter()
            .map(|(id, name, pending_since, checks)| PendingAccount {
                id: MembershipId::new(id),
                name,
                pending_since,
                checks,
            })
            .collect())
    }

    async fn pending_account_count(&self) -> Result<i64, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_scalar("SELECT count(*) FROM membership WHERE account_state = 'PENDING'")
            .fetch_one(&mut *connection)
            .await
            .map_err(failed)
    }

    async fn due_pending_accounts(
        &self,
        after: Duration,
        attempts: i32,
    ) -> Result<Vec<MembershipId>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT membership_id FROM membership \
             WHERE account_state = 'PENDING' AND account_checks < $2 \
               AND account_pending_since <= now() - make_interval(secs => $1) \
             ORDER BY account_pending_since, membership_id",
        )
        .bind(after.as_secs_f64())
        .bind(attempts)
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(ids.into_iter().map(MembershipId::new).collect())
    }

    async fn settle_pending(
        &self,
        id: MembershipId,
        since: OffsetDateTime,
        action: AccountAction,
        check: AccountCheck,
        undone: &[FieldChange],
        by: &ChangedBy,
    ) -> Result<bool, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let settled = match check {
            AccountCheck::Created | AccountCheck::Existed => {
                "UPDATE membership SET account_state = 'CREATED' \
                 WHERE membership_id = $1 AND account_state = 'PENDING' AND account_pending_since = $2"
            }
            AccountCheck::Missing => {
                "DELETE FROM membership \
                 WHERE membership_id = $1 AND account_state = 'PENDING' AND account_pending_since = $2"
            }
            AccountCheck::NotAnswered | AccountCheck::Resumed => {
                "UPDATE membership SET account_checks = account_checks + 1 \
                 WHERE membership_id = $1 AND account_state = 'PENDING' AND account_pending_since = $2"
            }
        };
        let changed = sqlx::query(settled)
            .bind(id.number())
            .bind(since)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        if changed.rows_affected() == 0 {
            return Ok(false);
        }
        if check == AccountCheck::Missing {
            record(&mut transaction, id, undone, by).await?;
        }
        act(&mut transaction, id, action, check, by).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(true)
    }
}

pub(super) fn failed(failure: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&failure);
    error!(error = %failure, "The membership store failed");
    StoreFailed
}
