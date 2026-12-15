use std::{future::pending, time::Duration};

use outlast::outbox::BoxError;
use sqlx::PgPool;
use tokio::time::sleep;
use tracing::{info, warn};

use super::money::{MoneyService, OldTopUp};

const AGAIN_AFTER_A_FAILED_ROUND: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Round {
    pub copied: i64,
    pub running: i64,
    pub money_service_starts_top_ups: bool,
}

impl Round {
    pub fn finished(self) -> bool {
        self.running == 0 && !self.money_service_starts_top_ups
    }
}

#[derive(Clone)]
pub struct OldTopUps {
    pool: PgPool,
    source: MoneyService,
}

impl OldTopUps {
    pub fn new(pool: PgPool, source: MoneyService) -> Self {
        Self { pool, source }
    }

    pub async fn copied(&self) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar("SELECT finished_at IS NOT NULL FROM old_top_up_copy")
            .fetch_one(&self.pool)
            .await
    }

    async fn keep(&self, old: &OldTopUp) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO top_up (request_id, membership_id, amount, requested_at, copied_status) VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (request_id) DO UPDATE SET copied_status = EXCLUDED.copied_status WHERE top_up.copied_status IS NOT NULL",
        )
        .bind(&old.request_id)
        .bind(&old.member)
        .bind(old.amount)
        .bind(old.requested_at)
        .bind(old.status.name())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn started_by_money_service(&self, request_id: &str) -> Result<bool, BoxError> {
        if self.copied().await? {
            return Ok(false);
        }
        let Some(old) = self.source.one(request_id).await? else {
            return Ok(false);
        };
        self.keep(&old).await?;
        Ok(true)
    }

    pub async fn round(&self) -> Result<Round, BoxError> {
        let mut round = Round {
            copied: 0,
            running: 0,
            money_service_starts_top_ups: false,
        };
        let mut after: Option<String> = None;
        loop {
            let read = self.source.after(after.as_deref()).await?;
            round.money_service_starts_top_ups |= read.money_service_starts_top_ups;
            for old in &read.top_ups {
                self.keep(old).await?;
                round.copied += 1;
                round.running += i64::from(old.running);
            }
            match read.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        sqlx::query(
            "UPDATE old_top_up_copy SET rounds = rounds + 1, copied = $1, running = $2, last_round_at = now(), \
             finished_at = CASE WHEN $3 THEN coalesce(finished_at, now()) END",
        )
        .bind(round.copied)
        .bind(round.running)
        .bind(round.finished())
        .execute(&self.pool)
        .await?;
        Ok(round)
    }

    pub async fn copy_every(self, every: Duration) {
        loop {
            match self.copied().await {
                Ok(true) => return pending().await,
                Ok(false) => {}
                Err(error) => {
                    warn!(%error, "Could not read whether the top-ups of money-service are copied");
                    sleep(every).await;
                    continue;
                }
            }
            match self.round().await {
                Ok(round) if round.finished() => info!(
                    copied = round.copied,
                    "money-service runs no top-up any more, and the top-ups it started are copied, so the list of top-ups answers from wallet-service alone"
                ),
                Ok(round) => info!(
                    copied = round.copied,
                    running = round.running,
                    money_service_starts_top_ups = round.money_service_starts_top_ups,
                    "Copied the top-ups money-service started, and it still starts or runs some, so they are copied again"
                ),
                Err(failure) => {
                    warn!(%failure, "Could not copy the top-ups money-service started, and tries again");
                    sleep(every.min(AGAIN_AFTER_A_FAILED_ROUND)).await;
                    continue;
                }
            }
            sleep(every).await;
        }
    }
}
