use jaypay_common::database::Database;
use sqlx::{FromRow, migrate::Migrator};
use tokio::sync::Mutex;
use tracing::error;

use crate::{
    application::{Members, StoreFailed},
    domain::{Membership, MembershipId, PageRequest, StoredMember},
};

pub const ID_BLOCK: i64 = 50;
const FIRST_ID: i64 = 1;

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

#[derive(Clone, Copy)]
struct IdBlock {
    next: i64,
    last: i64,
}

pub struct PgMembers {
    database: Database,
    ids: Mutex<Option<IdBlock>>,
}

impl PgMembers {
    pub fn new(database: Database) -> Self {
        Self {
            database,
            ids: Mutex::new(None),
        }
    }

    async fn next_value(&self) -> Result<i64, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_scalar("SELECT nextval('membership_seq')")
            .fetch_one(&mut *connection)
            .await
            .map_err(failed)
    }

    async fn next_id(&self) -> Result<MembershipId, StoreFailed> {
        let mut ids = self.ids.lock().await;
        let block = match *ids {
            Some(block) if block.next <= block.last => block,
            Some(_) => self.block_ending_at(self.next_value().await?),
            None => match self.next_value().await? {
                FIRST_ID => IdBlock {
                    next: FIRST_ID,
                    last: self.next_value().await?,
                },
                last => self.block_ending_at(last),
            },
        };
        *ids = Some(IdBlock {
            next: block.next + 1,
            ..block
        });
        Ok(MembershipId::new(block.next))
    }

    fn block_ending_at(&self, last: i64) -> IdBlock {
        IdBlock {
            next: last - (ID_BLOCK - 1),
            last,
        }
    }

    async fn members(&self, query: SqlQuery<'_>) -> Result<Vec<Membership>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let rows = query.fetch_all(&mut *connection).await.map_err(failed)?;
        Ok(rows.into_iter().map(Membership::from).collect())
    }

    async fn changed(
        &self,
        query: sqlx::query::Query<'_, sqlx::Postgres, sqlx::postgres::PgArguments>,
    ) -> Result<bool, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let done = query.execute(&mut *connection).await.map_err(failed)?;
        Ok(done.rows_affected() > 0)
    }
}

type SqlQuery<'q> = sqlx::query::QueryAs<'q, sqlx::Postgres, Row, sqlx::postgres::PgArguments>;

fn like_literal(text: &str) -> String {
    text.replace('!', "!!")
        .replace('%', "!%")
        .replace('_', "!_")
}

impl Members for PgMembers {
    async fn add(&self, member: &StoredMember) -> Result<MembershipId, StoreFailed> {
        let id = self.next_id().await?;
        self.changed(sqlx::query(
            "INSERT INTO membership (membership_id, name, email, address, is_valid, is_corp, refresh_token) \
             VALUES ($1, $2, $3, $4, $5, $6, '')",
        )
        .bind(id.number())
        .bind(&member.name)
        .bind(&member.sealed_email)
        .bind(&member.address)
        .bind(member.valid)
        .bind(member.corp))
        .await?;
        Ok(id)
    }

    async fn remove(&self, id: MembershipId) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query("DELETE FROM membership WHERE membership_id = $1").bind(id.number()),
        )
        .await?;
        Ok(())
    }

    async fn find(&self, id: MembershipId) -> Result<Option<Membership>, StoreFailed> {
        let found = self
            .members(sqlx::query_as(select_where!("membership_id = $1")).bind(id.number()))
            .await?;
        Ok(found.into_iter().next())
    }

    async fn change(&self, id: MembershipId, member: &StoredMember) -> Result<bool, StoreFailed> {
        self.changed(sqlx::query(
            "UPDATE membership SET name = $2, email = $3, address = $4, is_corp = $5, is_valid = $6, refresh_token = '' \
             WHERE membership_id = $1",
        )
        .bind(id.number())
        .bind(&member.name)
        .bind(&member.sealed_email)
        .bind(&member.address)
        .bind(member.corp)
        .bind(member.valid))
        .await
    }

    async fn at_address(&self, address: &str) -> Result<Vec<Membership>, StoreFailed> {
        self.members(sqlx::query_as(select_where!("address = $1")).bind(address))
            .await
    }

    async fn merchants(&self) -> Result<Vec<Membership>, StoreFailed> {
        self.members(sqlx::query_as(select_where!(
            "is_corp AND is_valid ORDER BY name, membership_id"
        )))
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
}

fn failed(failure: sqlx::Error) -> StoreFailed {
    error!(error = %failure, "The membership store failed");
    StoreFailed
}
