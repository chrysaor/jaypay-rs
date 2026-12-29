use std::time::Duration;

use jaypay_common::{
    database::Database,
    jobs::{Begun, Definition, Every, Job, LastRun, OpenRun, Standing, StartedBy},
};
use sqlx::PgConnection;
use tracing::{info, warn};
use uuid::Uuid;

use super::work::{Fence, Turned, post_a_part, put_behind};

pub const JOB: &str = "post-the-payments-of-batches";
const LONGEST_FAILURE: usize = 1000;

const STANDING: &str = "SELECT \
       EXISTS (SELECT 1 FROM scheduled_job_run WHERE job_name = $1 AND ended_at IS NULL) AS open, \
       coalesce( \
         (SELECT greatest( \
            min(queued_at), \
            (SELECT started_at FROM scheduled_job_run WHERE job_name = $1 ORDER BY run_id DESC LIMIT 1)) \
          FROM payout_batch_work work WHERE done_at IS NULL AND stopped_at IS NULL \
            AND NOT EXISTS (SELECT 1 FROM payout_batch_work first WHERE first.batch_id = work.batch_id \
              AND first.kind = 'CONFIRMATION' AND first.stopped_at IS NOT NULL) \
          HAVING count(*) > 0), \
         clock_timestamp()) AS started_last";

const START: &str = "INSERT INTO scheduled_job_run \
         (job_name, slot_start, started_by, asked_by_change, started_at, moved_at) \
     VALUES ($1, $2, $3, $4, $5, $5) ON CONFLICT DO NOTHING RETURNING run_id";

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

const END: &str = "UPDATE scheduled_job_run SET result = $3, failure = $4, ended_at = clock_timestamp(), \
         moved_at = clock_timestamp(), lease_id = NULL, leased_by = NULL, leased_until = NULL \
     WHERE run_id = $1 AND lease_id = $2 AND ended_at IS NULL";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    pub every: Every,
    pub payments_at_once: u32,
    pub lease: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            every: Every {
                period: Duration::from_secs(60),
                offset: Duration::ZERO,
            },
            payments_at_once: 1_000,
            lease: Duration::from_secs(60),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    Done,
    Stopped,
    LeaseLost,
    Failed(String),
}

#[derive(Clone)]
pub struct BatchPosting {
    database: Database,
    instance: String,
    pace: Pace,
}

impl BatchPosting {
    pub fn new(database: Database, instance: String, pace: Pace) -> Self {
        Self {
            database,
            instance,
            pace,
        }
    }

    pub async fn turn(&self) -> Result<Option<Ended>, sqlx::Error> {
        let lease_id = Uuid::now_v7();
        let Some(run_id) = sqlx::query_scalar(TAKE)
            .bind(JOB)
            .bind(lease_id)
            .bind(&self.instance)
            .bind(self.pace.lease.as_secs_f64())
            .fetch_optional(self.database.pool())
            .await?
        else {
            return Ok(None);
        };
        let fence = Fence {
            run_id,
            lease_id,
            lease: self.pace.lease,
        };
        let ended = match self.post(&fence).await {
            Ok(ended) => ended,
            Err(failure) => Ended::Failed(failure.to_string()),
        };
        let (result, failure) = match &ended {
            Ended::Done => ("DONE", None),
            Ended::Stopped => ("STOPPED", None),
            Ended::Failed(failure) => (
                "FAILED",
                Some(failure.chars().take(LONGEST_FAILURE).collect::<String>()),
            ),
            Ended::LeaseLost => {
                warn!(
                    run_id,
                    "Another instance goes on with the payments of the payout batches"
                );
                return Ok(Some(ended));
            }
        };
        sqlx::query(END)
            .bind(run_id)
            .bind(lease_id)
            .bind(result)
            .bind(&failure)
            .execute(self.database.pool())
            .await?;
        match failure {
            None => info!(
                run_id,
                result, "A run over the payments of the payout batches ended"
            ),
            Some(failure) => warn!(
                run_id,
                failure, "A run over the payments of the payout batches failed"
            ),
        }
        Ok(Some(ended))
    }

    async fn post(&self, fence: &Fence) -> Result<Ended, sqlx::Error> {
        let mut failed: Vec<Uuid> = Vec::new();
        let mut failures: Vec<String> = Vec::new();
        loop {
            match fence.held(self.database.pool()).await? {
                None => return Ok(Ended::LeaseLost),
                Some(true) => return Ok(Ended::Stopped),
                Some(false) => {}
            }
            let part = i64::from(self.pace.payments_at_once);
            match post_a_part(&self.database, fence, part, &failed).await? {
                Turned::Moved => {}
                Turned::LeaseLost => return Ok(Ended::LeaseLost),
                Turned::Failed { batch_id, failure } => {
                    warn!(%batch_id, error = %failure, "Could not post a part of a payout batch, the next run tries it again");
                    put_behind(&self.database, batch_id).await?;
                    failures.push(format!("{batch_id}: {failure}"));
                    failed.push(batch_id);
                }
                Turned::NothingLeft if failures.is_empty() => return Ok(Ended::Done),
                Turned::NothingLeft => return Ok(Ended::Failed(failures.join("; "))),
            }
        }
    }
}

impl Job for BatchPosting {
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
        let run: Option<i64> = sqlx::query_scalar(START)
            .bind(JOB)
            .bind(slot)
            .bind(begun.by.name())
            .bind(begun.by.change())
            .bind(begun.at)
            .fetch_optional(holding_the_job)
            .await?;
        Ok(run.is_some())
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
        BatchPosting::turn(self).await.map(|_| ())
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
