use std::time::Duration;

use outlast::outbox::BoxError;
use sqlx::{PgConnection, PgPool};
use tokio::time::sleep;
use tracing::{info, warn};

use super::history;
use super::money::{MoneyService, OldTopUp};

const AGAIN_AFTER_A_FAILED_ROUND: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Round {
    pub copied: i64,
    pub running: i64,
    pub waiting_for_a_person: i64,
    pub money_service_starts_top_ups: bool,
    pub money_service_drained: bool,
}

impl Round {
    pub fn finished(self) -> bool {
        self.running == 0
            && self.waiting_for_a_person == 0
            && !self.money_service_starts_top_ups
            && self.money_service_drained
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsedByMoneyService {
    No,
    ForATopUp,
    ForAnotherChange,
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

    async fn open_again(connection: &mut PgConnection) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE old_top_up_copy SET opened_again_in_round = rounds_started \
             WHERE opened_again_in_round IS DISTINCT FROM rounds_started",
        )
        .execute(&mut *connection)
        .await?;
        let opened = sqlx::query(
            "UPDATE old_top_up_copy SET finished_at = NULL WHERE finished_at IS NOT NULL",
        )
        .execute(&mut *connection)
        .await?;
        if opened.rows_affected() > 0 {
            warn!(
                "money-service starts top-ups again or a top-up it started can still change, so the copy of its top-ups is not finished any more"
            );
        }
        Ok(())
    }

    async fn keep(connection: &mut PgConnection, old: &OldTopUp) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO top_up (request_id, membership_id, amount, requested_at, copied_status) VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (request_id) DO UPDATE SET copied_status = EXCLUDED.copied_status \
             WHERE top_up.copied_status IS NOT NULL AND top_up.copied_status <> 'SUCCEEDED'",
        )
        .bind(&old.request_id)
        .bind(&old.member)
        .bind(old.amount)
        .bind(old.requested_at)
        .bind(old.status.name())
        .execute(connection)
        .await?;
        Ok(())
    }

    async fn keep_what_was_read(
        &self,
        top_ups: &[OldTopUp],
        money_service_starts_top_ups: bool,
    ) -> Result<(), sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        for old in top_ups {
            Self::keep(&mut transaction, old).await?;
        }
        if money_service_starts_top_ups || top_ups.iter().any(|old| old.running || old.in_review) {
            Self::open_again(&mut transaction).await?;
        }
        transaction.commit().await
    }

    pub async fn used_by_money_service(
        &self,
        request_id: &str,
    ) -> Result<UsedByMoneyService, BoxError> {
        let asked = self.source.one(request_id).await?;
        self.keep_what_was_read(asked.top_up.as_slice(), asked.money_service_starts_top_ups)
            .await?;
        match asked.top_up {
            Some(_) => Ok(UsedByMoneyService::ForATopUp),
            None if asked.used_for_another_change => Ok(UsedByMoneyService::ForAnotherChange),
            None => Ok(UsedByMoneyService::No),
        }
    }

    pub async fn read_those_of(&self, member: &str) -> Result<(), BoxError> {
        self.read(Some(member)).await?;
        Ok(())
    }

    async fn read(&self, member: Option<&str>) -> Result<Round, BoxError> {
        let mut round = Round {
            copied: 0,
            running: 0,
            waiting_for_a_person: 0,
            money_service_starts_top_ups: false,
            money_service_drained: true,
        };
        let mut after: Option<String> = None;
        loop {
            let read = self.source.after(member, after.as_deref()).await?;
            self.keep_what_was_read(&read.top_ups, read.money_service_starts_top_ups)
                .await?;
            for old in &read.top_ups {
                round.copied += 1;
                round.running += i64::from(old.running);
                round.waiting_for_a_person += i64::from(old.in_review);
            }
            round.money_service_starts_top_ups |= read.money_service_starts_top_ups;
            round.money_service_drained &= read.money_service_left.is_some_and(|left| left.drained);
            match read.next {
                Some(next) => after = Some(next),
                None => return Ok(round),
            }
        }
    }

    pub async fn round(&self) -> Result<Round, BoxError> {
        let started: i64 = sqlx::query_scalar(
            "UPDATE old_top_up_copy SET rounds_started = rounds_started + 1 RETURNING rounds_started",
        )
        .fetch_one(&self.pool)
        .await?;
        let round = self.read(None).await?;
        sqlx::query(
            "UPDATE old_top_up_copy SET rounds = rounds + 1, copied = $1, running = $2, waiting_for_a_person = $3, \
             last_round_at = now(), finished_at = CASE \
             WHEN $4 AND (opened_again_in_round IS NULL OR opened_again_in_round < $5) \
             THEN coalesce(finished_at, now()) END",
        )
        .bind(round.copied)
        .bind(round.running)
        .bind(round.waiting_for_a_person)
        .bind(round.finished())
        .bind(started)
        .execute(&self.pool)
        .await?;
        Ok(round)
    }

    async fn turn(&self) -> Result<(), BoxError> {
        history::keep_those_started_without_a_row(&self.pool, None).await?;
        if self.copied().await? {
            if !self.source.starts_top_ups().await? {
                return Ok(());
            }
            self.keep_what_was_read(&[], true).await?;
        }
        let round = self.round().await?;
        if round.finished() && self.copied().await? {
            info!(
                copied = round.copied,
                "money-service starts and runs no top-up any more and none of them waits for a person, and the top-ups it started are copied, so the list of top-ups answers from wallet-service alone"
            );
        } else {
            info!(
                copied = round.copied,
                running = round.running,
                waiting_for_a_person = round.waiting_for_a_person,
                money_service_starts_top_ups = round.money_service_starts_top_ups,
                money_service_drained = round.money_service_drained,
                "Copied the top-ups money-service started, and it still starts or runs some, one waits for a person or it has a message, a deadline or an approval of one left, so they are copied again"
            );
        }
        Ok(())
    }

    pub async fn copy_every(self, every: Duration) {
        loop {
            let pause = match self.turn().await {
                Ok(()) => every,
                Err(failure) => {
                    warn!(%failure, "Could not copy the top-ups money-service started, and tries again");
                    every.min(AGAIN_AFTER_A_FAILED_ROUND)
                }
            };
            sleep(pause).await;
        }
    }
}
