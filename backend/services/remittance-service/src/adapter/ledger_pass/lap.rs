use sqlx::FromRow;
use tracing::{info, warn};
use uuid::Uuid;

use super::{Evidence, LedgerPass, Moving, Pass, Stepped, told_as_ended};
use crate::adapter::remittance_reads::read_by_the_lap;

pub(super) const GIVEN_UP_AS_THE_LEDGER_WENT_BACK: &str =
    "the ledger went back or is another ledger";

pub(super) const TO_BEGIN: &str = "SELECT (SELECT lap_id FROM remittance_ledger_lap WHERE ended_at IS NULL) AS open, \
         now() >= started_at + make_interval(secs => $2) AS too_old \
     FROM remittance_ledger_pass WHERE pass_id = $1";

pub(super) const BEGIN: &str = "INSERT INTO remittance_ledger_lap (after_the_ledger_went_back, remittances_until) \
     SELECT $1, (SELECT remittance_id FROM remittance ORDER BY remittance_id DESC LIMIT 1) RETURNING lap_id";

pub(super) const READ_BY_THE_PASS: &str = concat!(
    "UPDATE remittance_ledger_pass SET lap_id = $2, lap_read_since = now() WHERE pass_id = $1 RETURNING ",
    leased!()
);

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Lap {
    pub(super) lap_id: i64,
    pub(super) remittances_read_to: Option<Uuid>,
    remittances_until: Option<Uuid>,
}

#[derive(Debug)]
pub(super) struct LapMoved {
    pub(super) from: Lap,
    pub(super) to: Option<Uuid>,
    pub(super) ends: bool,
    pub(super) held_by: Option<String>,
}

impl Lap {
    fn past(self, last: Uuid) -> LapMoved {
        LapMoved {
            from: self,
            to: Some(last),
            ends: false,
            held_by: None,
        }
    }

    fn past_the_last(self) -> LapMoved {
        LapMoved {
            to: self.remittances_until,
            from: self,
            ends: true,
            held_by: None,
        }
    }

    fn held_by(self, why: String) -> LapMoved {
        LapMoved {
            to: self.remittances_read_to,
            from: self,
            ends: false,
            held_by: Some(why),
        }
    }
}

impl LedgerPass {
    pub(super) async fn begin_to_read_again(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        if self.timing.reads_again_for.is_zero() {
            return self.end(pass).await;
        }
        let (open, too_old): (Option<i64>, bool) = sqlx::query_as(TO_BEGIN)
            .bind(pass.pass_id)
            .bind(self.timing.reads_again_until_it_is.as_secs_f64())
            .fetch_one(&self.pool)
            .await?;
        if too_old {
            return self.end(pass).await;
        }
        let still_leased = Pass {
            asks_failed: 0,
            ..pass.clone()
        };
        let mut transaction = self.pool.begin().await?;
        if self
            .moved(&mut transaction, &Moving::to(&still_leased))
            .await?
            .is_none()
        {
            return Ok(Stepped::Lost);
        }
        let lap_id = match open {
            Some(lap_id) => lap_id,
            None => {
                sqlx::query_scalar(BEGIN)
                    .bind(false)
                    .fetch_one(&mut *transaction)
                    .await?
            }
        };
        let reading: Pass = sqlx::query_as(READ_BY_THE_PASS)
            .bind(pass.pass_id)
            .bind(lap_id)
            .fetch_one(&mut *transaction)
            .await?;
        transaction.commit().await?;
        if open.is_none() {
            info!(
                pass_id = pass.pass_id,
                lap_id, "A lap over the old remittances began"
            );
        }
        Ok(Stepped::Moved(reading))
    }

    pub(super) async fn read_again(
        &self,
        pass: &Pass,
        size: usize,
    ) -> Result<Stepped, sqlx::Error> {
        let read = read_by_the_lap(
            &self.pool,
            pass.pass_id,
            self.timing.reads_again_for,
            self.timing.reads_again_until_it_is,
            size,
        )
        .await?;
        if read.reads_no_more {
            return self.end(pass).await;
        }
        match read.remittances.last() {
            None => self.lap_moves(pass, &read.lap.past_the_last()).await,
            Some((last, _)) => {
                let lap = if read.remittances.len() == size {
                    read.lap.past(*last)
                } else {
                    read.lap.past_the_last()
                };
                self.compare(pass, read.remittances, Some(lap)).await
            }
        }
    }

    async fn lap_moves(&self, pass: &Pass, lap: &LapMoved) -> Result<Stepped, sqlx::Error> {
        let next = Pass {
            asks_failed: 0,
            ..pass.clone()
        };
        let moving = Moving {
            lap: Some(lap),
            ..Moving::to(&next)
        };
        self.commit(&moving, &Evidence::new(), &[]).await
    }

    pub(super) async fn hold_the_lap(
        &self,
        pass: &Pass,
        lap: Lap,
        why: String,
    ) -> Result<Stepped, sqlx::Error> {
        let lap_id = lap.lap_id;
        let held = lap.held_by(why.clone());
        let next = Pass {
            asks_failed: 0,
            ..pass.clone()
        };
        let moving = Moving {
            lap: Some(&held),
            ..Moving::to(&next)
        };
        let mut transaction = self.pool.begin().await?;
        if self.moved(&mut transaction, &moving).await?.is_none() {
            return Ok(Stepped::Lost);
        }
        let ended = Self::ended(&mut transaction, pass).await?;
        transaction.commit().await?;
        warn!(
            pass_id = pass.pass_id,
            lap_id,
            why,
            "The lap over the old remittances stays where it is, and the next pass reads from the same place"
        );
        Ok(told_as_ended(ended))
    }
}
