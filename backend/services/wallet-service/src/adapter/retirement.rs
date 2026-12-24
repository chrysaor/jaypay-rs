use std::fmt;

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
    OldTopUpsNotCounted,
    OldTopUpsNotCopied { old_top_ups: i64 },
    NotCertified,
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
            Self::OldTopUpsNotCounted => f.write_str(
                "money-service names the retirement of the top-ups it started without legacyTopUps, the number of them, which money-service tells from 0.22.0 on",
            ),
            Self::OldTopUpsNotCopied { old_top_ups } => write!(
                f,
                "money-service retired {old_top_ups} top-ups it started and wallet-service holds no certified copy of them, which only wallet-service 0.21.0 makes"
            ),
            Self::NotCertified => f.write_str(
                "wallet-service holds a copy of top-ups money-service started and did not certify it, which only wallet-service 0.21.0 does",
            ),
        }
    }
}

impl NotConfirmed {
    pub fn needs_a_person(&self) -> bool {
        matches!(self, Self::OldTopUpsNotCopied { .. } | Self::NotCertified)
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
}

impl Retirement {
    pub fn new(pool: PgPool, money: MoneyService) -> Self {
        Self { pool, money }
    }

    pub async fn kept(&self) -> Result<Option<Uuid>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT retirement_id FROM old_top_up_copy WHERE certified_at IS NOT NULL",
        )
        .fetch_optional(&self.pool)
        .await
        .map(Option::flatten)
    }

    pub async fn confirmed(&self) -> Result<(), NotConfirmed> {
        if self.kept().await?.is_some() {
            return Ok(());
        }
        match self
            .money
            .retired()
            .await
            .map_err(NotConfirmed::NotAnswered)?
        {
            Retired::No => Err(NotConfirmed::NotRetired),
            Retired::As {
                old_top_ups: None, ..
            } => Err(NotConfirmed::OldTopUpsNotCounted),
            Retired::As {
                retirement_id,
                left,
                old_top_ups: Some(0),
            } => self.keep(retirement_id, left).await,
            Retired::As {
                old_top_ups: Some(old_top_ups),
                ..
            } => Err(NotConfirmed::OldTopUpsNotCopied { old_top_ups }),
        }
    }

    async fn keep(&self, told: Uuid, left: Drain) -> Result<(), NotConfirmed> {
        let mut transaction = self.pool.begin().await?;
        let kept: Option<Uuid> =
            sqlx::query_scalar("SELECT retirement_id FROM old_top_up_copy FOR UPDATE")
                .fetch_one(&mut *transaction)
                .await?;
        if kept.is_some() {
            return Ok(());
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
            "money-service retired no top-up it started and has no work of one left, and wallet-service copied none, so wallet-service keeps that retirement and starts top-ups"
        );
        Ok(())
    }
}
