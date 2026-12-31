use jaypay_business_zone::BusinessZone;
use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection, Row as _};
use time::OffsetDateTime;
use tracing::error;

use super::{old_payout_sender, persistence::current_account};
use crate::{
    COMPANY_BANK_ACCOUNT_NUMBER,
    application::{
        StoreFailed,
        payout_accounts::{Designations, Kept, WrittenAccount},
    },
    domain::{
        BusinessNumber,
        payout_account::{Decided, Designating, Designation, Destination, Source, eligible_at},
    },
};

#[derive(Clone)]
pub struct PgDesignations {
    database: Database,
    zone: BusinessZone,
}

#[derive(FromRow)]
struct Row {
    merchant_id: i64,
    revision: i64,
    account_id: i64,
    bank_code: String,
    account_number: String,
    holder_business_number: String,
    source: String,
    designated_at: OffsetDateTime,
    eligible_at: OffsetDateTime,
}

impl Row {
    fn designation(self) -> Result<Designation, sqlx::Error> {
        let unreadable = |column: &str| {
            sqlx::Error::Decode(format!("payout_designation holds an unknown {column}").into())
        };
        Ok(Designation {
            merchant_id: self.merchant_id,
            revision: self.revision,
            account_id: self.account_id,
            destination: Destination::named(&self.bank_code, &self.account_number)
                .ok_or_else(|| unreadable("account"))?,
            holder: BusinessNumber::parse(&self.holder_business_number)
                .ok_or_else(|| unreadable("holder"))?,
            source: Source::parse(&self.source).ok_or_else(|| unreadable("source"))?,
            designated_at: self.designated_at,
            eligible_at: self.eligible_at,
        })
    }
}

fn failed(failure: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&failure);
    error!(error = %failure, "The payout account of a merchant was not read or kept");
    StoreFailed
}

pub(super) async fn last_of(
    db: &mut PgConnection,
    merchant_id: i64,
) -> Result<Option<Designation>, sqlx::Error> {
    sqlx::query_as::<_, Row>(
        "SELECT merchant_id, revision, account_id, bank_code, account_number, holder_business_number, \
         source, designated_at, eligible_at \
         FROM payout_designation JOIN merchant_bank_account USING (merchant_id, account_id) \
         WHERE merchant_id = $1 ORDER BY revision DESC LIMIT 1",
    )
    .bind(merchant_id)
    .fetch_optional(db)
    .await?
    .map(Row::designation)
    .transpose()
}

async fn account_of(db: &mut PgConnection, designating: &Designating) -> Result<i64, sqlx::Error> {
    let destination = &designating.destination;
    let known = sqlx::query_scalar(
        "SELECT account_id FROM merchant_bank_account \
         WHERE merchant_id = $1 AND bank_code = $2 AND account_number = $3",
    )
    .bind(designating.merchant_id)
    .bind(destination.bank().code())
    .bind(destination.account_number())
    .fetch_optional(&mut *db)
    .await?;
    match known {
        Some(account_id) => Ok(account_id),
        None => {
            sqlx::query_scalar(
                "INSERT INTO merchant_bank_account (merchant_id, bank_code, account_number) \
                 VALUES ($1, $2, $3) RETURNING account_id",
            )
            .bind(designating.merchant_id)
            .bind(destination.bank().code())
            .bind(destination.account_number())
            .fetch_one(db)
            .await
        }
    }
}

impl PgDesignations {
    pub fn new(database: Database, zone: BusinessZone) -> Self {
        Self { database, zone }
    }

    async fn kept(&self, designating: &Designating) -> Result<Kept, sqlx::Error> {
        let mut tx = self.database.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 292))")
            .bind(designating.merchant_id.to_string())
            .execute(&mut *tx)
            .await?;
        let revision = match designating.against(last_of(&mut tx, designating.merchant_id).await?) {
            Decided::Designate { revision } => revision,
            Decided::Keep(before) => return Ok(Kept::Before(before)),
            Decided::ChangedMeanwhile(now) => return Ok(Kept::ChangedMeanwhile(now)),
            Decided::NotDesignated => return Ok(Kept::NotDesignated),
        };
        if !old_payout_sender::is_closed(&mut tx).await? {
            return Ok(Kept::OldPayoutSenderOpen);
        }
        let designated_at: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *tx)
            .await?;
        let eligible_at = match eligible_at(&self.zone, designated_at) {
            Ok(eligible_at) => eligible_at,
            Err(missing) => return Ok(Kept::HolidaysNotListed { year: missing.year }),
        };
        let account_id = account_of(&mut tx, designating).await?;
        sqlx::query(
            "INSERT INTO payout_designation (merchant_id, revision, account_id, holder_business_number, \
             source, actor, designated_at, eligible_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(designating.merchant_id)
        .bind(revision)
        .bind(account_id)
        .bind(designating.holder.as_str())
        .bind(designating.source.name())
        .bind(&designating.actor)
        .bind(designated_at)
        .bind(eligible_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Kept::Designated(Designation {
            merchant_id: designating.merchant_id,
            revision,
            account_id,
            destination: designating.destination.clone(),
            holder: designating.holder.clone(),
            source: designating.source,
            designated_at,
            eligible_at,
        }))
    }
}

impl Designations for PgDesignations {
    async fn funding_registration(&self, merchant_id: i64) -> Result<Option<i64>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query(current_account!())
            .bind(merchant_id.to_string())
            .bind(COMPANY_BANK_ACCOUNT_NUMBER)
            .fetch_optional(&mut *connection)
            .await
            .and_then(|found| {
                found
                    .map(|row| row.try_get("registered_bank_account_id"))
                    .transpose()
            })
            .map_err(failed)
    }

    async fn registered(
        &self,
        merchant_id: i64,
        registration: i64,
    ) -> Result<Option<WrittenAccount>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let written: Option<(Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT bank_name, bank_account_number FROM registered_bank_account \
             WHERE registered_bank_account_id = $1 AND membership_id = $2",
        )
        .bind(registration)
        .bind(merchant_id.to_string())
        .fetch_optional(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(written.map(|(bank_name, account_number)| WrittenAccount {
            bank_name: bank_name.unwrap_or_default(),
            account_number: account_number.unwrap_or_default(),
        }))
    }

    async fn current(&self, merchant_id: i64) -> Result<Option<Designation>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        last_of(&mut connection, merchant_id).await.map_err(failed)
    }

    async fn old_payout_sender_closed(&self) -> Result<bool, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        old_payout_sender::is_closed(&mut connection)
            .await
            .map_err(failed)
    }

    async fn designate(&self, designating: &Designating) -> Result<Kept, StoreFailed> {
        self.kept(designating).await.map_err(failed)
    }
}
