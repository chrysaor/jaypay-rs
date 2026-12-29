use std::time::Duration;

use jaypay_common::{
    database::Database,
    jobs::{
        Begun, Definition, Ending, Every, HeldRun, Job, LastRun, LeasedRuns, OpenRun, Standing,
        StartedBy,
    },
};
use sqlx::PgConnection;
use tracing::{info, warn};
use uuid::Uuid;

use super::work::{Turned, post_a_part, put_behind};

pub const JOB: &str = "post-the-payments-of-batches";

const STANDING: &str = "SELECT \
       EXISTS (SELECT 1 FROM scheduled_job_run WHERE job_name = $1 AND ended_at IS NULL) AS open, \
       coalesce( \
         (SELECT greatest( \
            min(queued_at), \
            (SELECT started_at FROM scheduled_job_run WHERE job_name = $1 ORDER BY run_id DESC LIMIT 1)) \
          FROM (SELECT greatest(queued_at, (SELECT max(asked_at) FROM payout_batch_recheck again \
                WHERE again.batch_id = work.batch_id AND again.kind = work.kind)) AS queued_at \
              FROM payout_batch_work work WHERE done_at IS NULL AND stopped_at IS NULL \
              AND NOT EXISTS (SELECT 1 FROM payout_batch_work first WHERE first.batch_id = work.batch_id \
                AND first.kind = 'CONFIRMATION' AND first.stopped_at IS NOT NULL) \
            UNION ALL SELECT greatest(queued_at, (SELECT max(asked_at) FROM payout_batch_recheck again \
                WHERE again.batch_id = draft.batch_id AND again.kind = 'DRAFT')) FROM payout_batch_draft draft \
              WHERE sealed_at IS NULL AND emptied_at IS NULL AND stopped_at IS NULL) waiting \
          HAVING count(*) > 0), \
         clock_timestamp()) AS started_last";

const START: &str = "INSERT INTO scheduled_job_run \
         (job_name, slot_start, started_by, asked_by_change, started_at, moved_at) \
     VALUES ($1, $2, $3, $4, $5, $5) ON CONFLICT DO NOTHING RETURNING run_id";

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
    runs: LeasedRuns,
    pace: Pace,
}

impl BatchPosting {
    pub fn new(database: Database, instance: String, pace: Pace) -> Self {
        let runs = LeasedRuns::new(
            database.pool().clone(),
            JOB,
            pace.every,
            instance,
            pace.lease,
        );
        Self {
            database,
            runs,
            pace,
        }
    }

    pub async fn turn(&self) -> Result<Option<Ended>, sqlx::Error> {
        let Some(held) = self.runs.take().await? else {
            return Ok(None);
        };
        let run_id = held.run_id;
        let ended = match self.post(&held).await {
            Ok(ended) => ended,
            Err(failure) => Ended::Failed(failure.to_string()),
        };
        let ending = match &ended {
            Ended::Done => Ending::Done,
            Ended::Stopped => Ending::Stopped,
            Ended::Failed(failure) => Ending::Failed(failure),
            Ended::LeaseLost => {
                warn!(
                    run_id,
                    "Another instance goes on with the payments of the payout batches"
                );
                return Ok(Some(ended));
            }
        };
        self.runs.end(&held, ending).await?;
        match ending {
            Ending::Failed(failure) => warn!(
                run_id,
                failure, "A run over the payments of the payout batches failed"
            ),
            _ => info!(
                run_id,
                ?ending,
                "A run over the payments of the payout batches ended"
            ),
        }
        Ok(Some(ended))
    }

    async fn post(&self, held: &HeldRun) -> Result<Ended, sqlx::Error> {
        let mut failed: Vec<Uuid> = Vec::new();
        let mut failures: Vec<String> = Vec::new();
        loop {
            match self.runs.stop_asked_while_held(held, 0).await? {
                None => return Ok(Ended::LeaseLost),
                Some(true) => return Ok(Ended::Stopped),
                Some(false) => {}
            }
            let part = i64::from(self.pace.payments_at_once);
            match post_a_part(&self.database, &self.runs, held, part, &failed).await? {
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
        self.runs.ask_to_stop(holding_the_job, change).await
    }

    async fn turn(&self) -> Result<(), sqlx::Error> {
        BatchPosting::turn(self).await.map(|_| ())
    }

    async fn open_run(&self, reading: &mut PgConnection) -> Result<Option<OpenRun>, sqlx::Error> {
        self.runs.open_run(reading).await
    }

    async fn last_run(&self, reading: &mut PgConnection) -> Result<Option<LastRun>, sqlx::Error> {
        self.runs.last_run(reading).await
    }
}
