use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use jaypay_common::jobs::{Begun, Definition, Every, Job, LastRun, OpenRun, Standing, StartedBy};
use sqlx::{PgConnection, PgPool};
use tracing::{info, warn};
use uuid::Uuid;

use super::persistence::INBOX_CONSUMER;

pub const JOB: &str = "forget-handled-recharges";
const LONGEST_FAILURE: usize = 1000;

const STANDING: &str = "SELECT EXISTS (SELECT 1 FROM scheduled_job_run WHERE job_name = $1 AND ended_at IS NULL) AS open, \
     (SELECT started_at FROM scheduled_job_run WHERE job_name = $1 ORDER BY run_id DESC LIMIT 1) AS started_last";

const START: &str = "INSERT INTO scheduled_job_run \
         (job_name, slot_start, slots_passed_over, started_by, asked_by_change, started_at, moved_at) \
     SELECT $1, $2, coalesce(greatest(( \
             SELECT round(extract(epoch FROM $2 - max(slot_start)) / nullif($3, 0))::bigint - 1 \
             FROM scheduled_job_run WHERE job_name = $1), 0), 0), $4, $5, $6, $6 \
     ON CONFLICT DO NOTHING RETURNING slots_passed_over";

const ASK_TO_STOP: &str = "UPDATE scheduled_job_run SET stop_asked_by_change = $2 \
     WHERE job_name = $1 AND ended_at IS NULL AND stop_asked_by_change IS NULL";

const OPEN_RUN: &str = "SELECT run_id, started_at, started_by, moved_at, stop_asked_by_change, leased_by, leased_until \
     FROM scheduled_job_run WHERE job_name = $1 AND ended_at IS NULL";

const LAST_RUN: &str = "SELECT run_id, started_at, ended_at, started_by, result, result = 'STOPPED' AS stopped, failure \
     FROM scheduled_job_run WHERE job_name = $1 AND ended_at IS NOT NULL ORDER BY run_id DESC LIMIT 1";

const TAKE: &str = "UPDATE scheduled_job_run SET lease_id = $2, leased_by = $3, \
         leased_until = clock_timestamp() + make_interval(secs => $4), moved_at = clock_timestamp() \
     WHERE job_name = $1 AND ended_at IS NULL AND (leased_until IS NULL OR leased_until <= clock_timestamp()) \
     RETURNING run_id";

const HOLD: &str = "UPDATE scheduled_job_run SET leased_until = clock_timestamp() + make_interval(secs => $3), \
         moved_at = clock_timestamp() \
     WHERE run_id = $1 AND lease_id = $2 AND ended_at IS NULL AND leased_until > clock_timestamp() \
     RETURNING stop_asked_by_change IS NOT NULL";

const FORGOT: &str = "UPDATE scheduled_job_run SET done = done + $2 WHERE run_id = $1";

const END: &str = "UPDATE scheduled_job_run SET result = $3, failure = $4, ended_at = clock_timestamp(), \
         moved_at = clock_timestamp(), lease_id = NULL, leased_by = NULL, leased_until = NULL \
     WHERE run_id = $1 AND lease_id = $2 AND ended_at IS NULL";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    pub keep: Duration,
    pub every: Every,
    pub at_once: u32,
    pub lease: Duration,
}

#[derive(Clone, Debug, Default)]
pub struct ToldToEnd(Arc<AtomicBool>);

impl ToldToEnd {
    pub fn tell(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    fn told(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub run_id: i64,
    pub lease_id: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Batch {
    Forgot(u64),
    Done,
    Stopped,
    LeaseLost,
}

#[derive(Clone, Debug)]
pub struct Forgetting {
    pool: PgPool,
    instance: String,
    pace: Pace,
    told_to_end: ToldToEnd,
}

impl Forgetting {
    pub fn new(pool: PgPool, instance: String, pace: Pace, told_to_end: ToldToEnd) -> Self {
        Self {
            pool,
            instance,
            pace,
            told_to_end,
        }
    }

    pub async fn take(&self) -> Result<Option<Held>, sqlx::Error> {
        let lease_id = Uuid::now_v7();
        let run_id = sqlx::query_scalar(TAKE)
            .bind(JOB)
            .bind(lease_id)
            .bind(&self.instance)
            .bind(self.pace.lease.as_secs_f64())
            .fetch_optional(&self.pool)
            .await?;
        Ok(run_id.map(|run_id| Held { run_id, lease_id }))
    }

    pub async fn batch(&self, held: &Held) -> Result<Batch, sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        let stop_asked: Option<bool> = sqlx::query_scalar(HOLD)
            .bind(held.run_id)
            .bind(held.lease_id)
            .bind(self.pace.lease.as_secs_f64())
            .fetch_optional(&mut *transaction)
            .await?;
        let Some(stop_asked) = stop_asked else {
            return Ok(Batch::LeaseLost);
        };
        let batch = if stop_asked || self.told_to_end.told() {
            Batch::Stopped
        } else {
            let forgotten = outlast::inbox::forget(
                &mut *transaction,
                INBOX_CONSUMER,
                self.pace.keep,
                self.pace.at_once,
            )
            .await?;
            sqlx::query(FORGOT)
                .bind(held.run_id)
                .bind(i64::try_from(forgotten).unwrap_or(i64::MAX))
                .execute(&mut *transaction)
                .await?;
            match forgotten {
                0 => Batch::Done,
                forgotten => Batch::Forgot(forgotten),
            }
        };
        let result = match batch {
            Batch::Done => Some("DONE"),
            Batch::Stopped => Some("STOPPED"),
            Batch::Forgot(_) | Batch::LeaseLost => None,
        };
        if let Some(result) = result {
            end(&mut transaction, held, result, None).await?;
        }
        transaction.commit().await?;
        Ok(batch)
    }

    pub async fn turn(&self) -> Result<Option<Batch>, sqlx::Error> {
        let Some(held) = self.take().await? else {
            return Ok(None);
        };
        let mut forgotten = 0;
        let ended = loop {
            match self.batch(&held).await {
                Ok(Batch::Forgot(batch)) => forgotten += batch,
                Ok(ended) => break ended,
                Err(failure) => {
                    self.failed(&held, &failure).await;
                    return Err(failure);
                }
            }
        };
        match ended {
            Batch::LeaseLost => warn!(
                run = held.run_id,
                forgotten,
                "Lost the lease of a run that deletes the records of recharges handled long ago, so the wake after it goes on with the run"
            ),
            Batch::Stopped => info!(
                run = held.run_id,
                forgotten,
                "Stopped before every record of a recharge handled long ago was deleted, and the run of the next slot deletes the rest"
            ),
            Batch::Done | Batch::Forgot(_) => info!(
                run = held.run_id,
                forgotten, "Deleted the records of recharges handled long ago"
            ),
        }
        Ok(Some(ended))
    }

    async fn failed(&self, held: &Held, failure: &sqlx::Error) {
        let said: String = failure.to_string().chars().take(LONGEST_FAILURE).collect();
        let closed = async {
            let mut connection = self.pool.acquire().await?;
            end(&mut connection, held, "FAILED", Some(&said)).await
        };
        if let Err(not_closed) = closed.await {
            warn!(run = held.run_id, error = %not_closed, "Could not close a failed run that deletes the records of recharges handled long ago, so it stays open until its lease is over");
        }
    }
}

async fn end(
    holding_the_run: &mut PgConnection,
    held: &Held,
    result: &str,
    failure: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(END)
        .bind(held.run_id)
        .bind(held.lease_id)
        .bind(result)
        .bind(failure)
        .execute(holding_the_run)
        .await?;
    Ok(())
}

impl Job for Forgetting {
    fn definition(&self) -> Definition {
        Definition {
            name: JOB,
            schedule: self.pace.every,
        }
    }

    async fn standing(&self, holding_the_job: &mut PgConnection) -> Result<Standing, sqlx::Error> {
        let (open, started_last) = sqlx::query_as(STANDING)
            .bind(JOB)
            .fetch_one(holding_the_job)
            .await?;
        Ok(Standing { open, started_last })
    }

    async fn begin(
        &self,
        holding_the_job: &mut PgConnection,
        begun: Begun,
    ) -> Result<bool, sqlx::Error> {
        let slot = match begun.by {
            StartedBy::Timer => Some(self.pace.every.slot_of(begun.at)),
            StartedBy::Staff { .. } => None,
        };
        let passed_over: Option<i64> = sqlx::query_scalar(START)
            .bind(JOB)
            .bind(slot)
            .bind(self.pace.every.period.as_secs_f64())
            .bind(begun.by.name())
            .bind(begun.by.change())
            .bind(begun.at)
            .fetch_optional(holding_the_job)
            .await?;
        if let Some(passed_over) = passed_over.filter(|passed_over| *passed_over > 0) {
            warn!(
                passed_over,
                "No run deleted the records of recharges handled long ago in the slots before this one, and this run is the one of its own slot"
            );
        }
        Ok(passed_over.is_some())
    }

    async fn ask_to_stop(
        &self,
        holding_the_job: &mut PgConnection,
        change: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(ASK_TO_STOP)
            .bind(JOB)
            .bind(change)
            .execute(holding_the_job)
            .await?;
        Ok(())
    }

    async fn turn(&self) -> Result<(), sqlx::Error> {
        Forgetting::turn(self).await.map(|_| ())
    }

    async fn open_run(&self, reading: &mut PgConnection) -> Result<Option<OpenRun>, sqlx::Error> {
        sqlx::query_as(OPEN_RUN)
            .bind(JOB)
            .fetch_optional(reading)
            .await
    }

    async fn last_run(&self, reading: &mut PgConnection) -> Result<Option<LastRun>, sqlx::Error> {
        sqlx::query_as(LAST_RUN)
            .bind(JOB)
            .fetch_optional(reading)
            .await
    }
}
