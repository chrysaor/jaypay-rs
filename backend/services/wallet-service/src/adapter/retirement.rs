use std::{
    fmt,
    sync::{Arc, Mutex},
};

use sqlx::PgPool;
use tracing::warn;
use uuid::Uuid;

use super::{
    NotAnswered,
    money::{DRAIN_VERSION, Drain, MoneyService, Retired},
};

pub const ADOPTED_BY: &str = "wallet-service";

#[derive(Debug)]
pub enum NotConfirmed {
    NotRead(sqlx::Error),
    NotAnswered(NotAnswered),
    NotRetired,
    NotCertified,
    Differs { kept: Uuid, told: Uuid },
}

impl fmt::Display for NotConfirmed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRead(failure) => write!(
                f,
                "the retirement that wallet-service keeps could not be read: {failure}"
            ),
            Self::NotAnswered(failure) => failure.fmt(f),
            Self::NotRetired => f.write_str(
                "money-service does not say that the top-ups it started are retired and that no work of them is left",
            ),
            Self::NotCertified => f.write_str(
                "wallet-service holds a copy of top-ups money-service started and did not certify it, which only wallet-service 0.21.0 does",
            ),
            Self::Differs { kept, told } => write!(
                f,
                "wallet-service keeps the retirement {kept} of the top-ups money-service started and money-service names the retirement {told}"
            ),
        }
    }
}

impl NotConfirmed {
    pub fn needs_a_person(&self) -> bool {
        matches!(self, Self::NotCertified | Self::Differs { .. })
    }
}

impl From<sqlx::Error> for NotConfirmed {
    fn from(failure: sqlx::Error) -> Self {
        Self::NotRead(failure)
    }
}

#[derive(Clone)]
pub struct Retirement {
    pool: PgPool,
    money: MoneyService,
    agreed: Arc<Mutex<Option<Uuid>>>,
}

impl Retirement {
    pub fn new(pool: PgPool, money: MoneyService) -> Self {
        Self {
            pool,
            money,
            agreed: Arc::default(),
        }
    }

    pub async fn kept(&self) -> Result<Option<Uuid>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT retirement_id FROM old_top_up_copy WHERE certified_at IS NOT NULL",
        )
        .fetch_optional(&self.pool)
        .await
        .map(Option::flatten)
    }

    fn agreed_on(&self, retirement_id: Uuid) -> bool {
        *self.agreed.lock().unwrap_or_else(|held| held.into_inner()) == Some(retirement_id)
    }

    fn agree_on(&self, retirement_id: Uuid) {
        *self.agreed.lock().unwrap_or_else(|held| held.into_inner()) = Some(retirement_id);
    }

    pub async fn confirmed(&self) -> Result<(), NotConfirmed> {
        let kept = self.kept().await?;
        if kept.is_some_and(|kept| self.agreed_on(kept)) {
            return Ok(());
        }
        let (told, left) = match self
            .money
            .retired()
            .await
            .map_err(NotConfirmed::NotAnswered)?
        {
            Retired::As {
                retirement_id,
                left,
            } => (retirement_id, left),
            Retired::No => return Err(NotConfirmed::NotRetired),
        };
        let kept = match kept {
            Some(kept) => kept,
            None => self.adopted(told, left).await?,
        };
        if kept != told {
            return Err(NotConfirmed::Differs { kept, told });
        }
        self.agree_on(kept);
        Ok(())
    }

    async fn adopted(&self, told: Uuid, left: Drain) -> Result<Uuid, NotConfirmed> {
        let mut transaction = self.pool.begin().await?;
        let kept: Option<Uuid> =
            sqlx::query_scalar("SELECT retirement_id FROM old_top_up_copy FOR UPDATE")
                .fetch_one(&mut *transaction)
                .await?;
        if let Some(kept) = kept {
            return Ok(kept);
        }
        let copied: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM top_up WHERE copied_status IS NOT NULL)",
        )
        .fetch_one(&mut *transaction)
        .await?;
        if copied {
            return Err(NotConfirmed::NotCertified);
        }
        let comparison_id: i64 = sqlx::query_scalar(
            "INSERT INTO handover_comparison (asked_by, ended_at, copy_finished, old_top_ups, \
             old_top_ups_not_copied_yet, differences, money_service_drained, money_service_left) \
             VALUES ($1, now(), true, 0, 0, 0, true, $2) RETURNING comparison_id",
        )
        .bind(ADOPTED_BY)
        .bind(sqlx::types::Json(left))
        .fetch_one(&mut *transaction)
        .await?;
        sqlx::query(
            "UPDATE old_top_up_copy SET retirement_id = $1, certified_at = now(), final_comparison_id = $2, \
             finished_at = now(), drain_version = $3, drain_version_finished_at = now(), revision = revision + 1",
        )
        .bind(told)
        .bind(comparison_id)
        .bind(DRAIN_VERSION)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        warn!(
            retirement_id = %told,
            comparison_id,
            "money-service retired the top-ups it started and has no work of them left, and wallet-service copied none, so wallet-service keeps that retirement and starts top-ups"
        );
        Ok(told)
    }
}
