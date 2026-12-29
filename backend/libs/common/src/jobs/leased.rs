use std::time::Duration;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{Begun, Every, LastRun, OpenRun, Standing, StartedBy};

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
         moved_at = clock_timestamp(), done = done + $4 \
     WHERE run_id = $1 AND lease_id = $2 AND ended_at IS NULL AND leased_until > clock_timestamp() \
     RETURNING stop_asked_by_change IS NOT NULL";

const END: &str = "UPDATE scheduled_job_run SET result = $3, failure = $4, ended_at = clock_timestamp(), \
         moved_at = clock_timestamp(), lease_id = NULL, leased_by = NULL, leased_until = NULL \
     WHERE run_id = $1 AND lease_id = $2 AND ended_at IS NULL";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub run_id: i64,
    pub lease_id: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending<'a> {
    Done,
    Stopped,
    Failed(&'a str),
}

#[derive(Clone, Debug)]
pub struct LeasedRuns {
    pool: PgPool,
    job_name: &'static str,
    every: Every,
    instance: String,
    lease: Duration,
}

impl LeasedRuns {
    pub fn new(
        pool: PgPool,
        job_name: &'static str,
        every: Every,
        instance: String,
        lease: Duration,
    ) -> Self {
        Self {
            pool,
            job_name,
            every,
            instance,
            lease,
        }
    }

    pub fn every(&self) -> Every {
        self.every
    }

    pub async fn take(&self) -> Result<Option<Held>, sqlx::Error> {
        let lease_id = Uuid::now_v7();
        let run_id = sqlx::query_scalar(TAKE)
            .bind(self.job_name)
            .bind(lease_id)
            .bind(&self.instance)
            .bind(self.lease.as_secs_f64())
            .fetch_optional(&self.pool)
            .await?;
        Ok(run_id.map(|run_id| Held { run_id, lease_id }))
    }

    pub async fn stop_asked_while_held(
        &self,
        held: &Held,
        done: u64,
    ) -> Result<Option<bool>, sqlx::Error> {
        let mut connection = self.pool.acquire().await?;
        self.stop_asked_while_held_in(&mut connection, held, done)
            .await
    }

    pub async fn stop_asked_while_held_in(
        &self,
        connection: &mut PgConnection,
        held: &Held,
        done: u64,
    ) -> Result<Option<bool>, sqlx::Error> {
        sqlx::query_scalar(HOLD)
            .bind(held.run_id)
            .bind(held.lease_id)
            .bind(self.lease.as_secs_f64())
            .bind(i64::try_from(done).unwrap_or(i64::MAX))
            .fetch_optional(connection)
            .await
    }

    pub async fn end(&self, held: &Held, ending: Ending<'_>) -> Result<(), sqlx::Error> {
        let (result, failure) = match ending {
            Ending::Done => ("DONE", None),
            Ending::Stopped => ("STOPPED", None),
            Ending::Failed(why) => (
                "FAILED",
                Some(why.chars().take(LONGEST_FAILURE).collect::<String>()),
            ),
        };
        sqlx::query(END)
            .bind(held.run_id)
            .bind(held.lease_id)
            .bind(result)
            .bind(failure)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn standing(
        &self,
        holding_the_job: &mut PgConnection,
    ) -> Result<Standing, sqlx::Error> {
        let (open, started_last) = sqlx::query_as(STANDING)
            .bind(self.job_name)
            .fetch_one(holding_the_job)
            .await?;
        Ok(Standing { open, started_last })
    }

    pub async fn begin(
        &self,
        holding_the_job: &mut PgConnection,
        begun: Begun,
    ) -> Result<bool, sqlx::Error> {
        let slot = match begun.by {
            StartedBy::Timer => Some(self.every.slot_of(begun.at)),
            StartedBy::Staff { .. } => None,
        };
        let passed_over: Option<i64> = sqlx::query_scalar(START)
            .bind(self.job_name)
            .bind(slot)
            .bind(self.every.period.as_secs_f64())
            .bind(begun.by.name())
            .bind(begun.by.change())
            .bind(begun.at)
            .fetch_optional(holding_the_job)
            .await?;
        Ok(passed_over.is_some())
    }

    pub async fn ask_to_stop(
        &self,
        holding_the_job: &mut PgConnection,
        change: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(ASK_TO_STOP)
            .bind(self.job_name)
            .bind(change)
            .execute(holding_the_job)
            .await?;
        Ok(())
    }

    pub async fn open_run(
        &self,
        reading: &mut PgConnection,
    ) -> Result<Option<OpenRun>, sqlx::Error> {
        sqlx::query_as(OPEN_RUN)
            .bind(self.job_name)
            .fetch_optional(reading)
            .await
    }

    pub async fn last_run(
        &self,
        reading: &mut PgConnection,
    ) -> Result<Option<LastRun>, sqlx::Error> {
        sqlx::query_as(LAST_RUN)
            .bind(self.job_name)
            .fetch_optional(reading)
            .await
    }
}
