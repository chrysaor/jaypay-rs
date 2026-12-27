use std::time::Duration;

use jaypay_common::jobs::{Begun, Definition, Every, Job, LastRun, OpenRun, Standing, StartedBy};
use sqlx::{PgConnection, PgPool};
use tracing::{info, warn};
use uuid::Uuid;

use crate::{
    COMPANY_BANK_ACCOUNT_NUMBER,
    application::{Members, Told},
};

pub const JOB: &str = "tell-of-confirmed-bank-accounts";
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

const MEMBERS_TO_TELL: &str = "SELECT change.membership_id FROM bank_account_change change \
     JOIN registered_bank_account account ON account.registered_bank_account_id = change.account_after \
     WHERE change.changed_at > clock_timestamp() - make_interval(secs => $1) \
         AND change.membership_id > $2 AND account.linked_status_is_valid AND account.bank_account_number <> $4 \
         AND change.reason_code IS DISTINCT FROM 'REGISTERED_BEFORE_THE_CHANGE_RECORDS' \
         AND NOT EXISTS (SELECT 1 FROM bank_account_change later \
             WHERE later.membership_id = change.membership_id AND later.change_id > change.change_id) \
     ORDER BY change.membership_id LIMIT $3";

const NOT_ANSWERED: &str =
    "membership-service did not answer a notice, and the run of the next slot tells again";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    pub of_the_last: Duration,
    pub every: Every,
    pub at_once: u32,
    pub lease: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Held {
    run_id: i64,
    lease_id: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    Done,
    Stopped,
    LeaseLost,
    NotTaken(u64),
    NotAnswered,
}

#[derive(Clone, Debug)]
pub struct AccountNotices<M> {
    pool: PgPool,
    members: M,
    instance: String,
    pace: Pace,
}

impl<M: Members> AccountNotices<M> {
    pub fn new(pool: PgPool, members: M, instance: String, pace: Pace) -> Self {
        Self {
            pool,
            members,
            instance,
            pace,
        }
    }

    async fn take(&self) -> Result<Option<Held>, sqlx::Error> {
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

    async fn holds(&self, held: &Held, told: u64) -> Result<Option<bool>, sqlx::Error> {
        sqlx::query_scalar(HOLD)
            .bind(held.run_id)
            .bind(held.lease_id)
            .bind(self.pace.lease.as_secs_f64())
            .bind(i64::try_from(told).unwrap_or(i64::MAX))
            .fetch_optional(&self.pool)
            .await
    }

    async fn told_to_end(&self, held: &Held, told: &mut u64) -> Result<Option<Ended>, sqlx::Error> {
        Ok(match self.holds(held, std::mem::take(told)).await? {
            None => Some(Ended::LeaseLost),
            Some(true) => Some(Ended::Stopped),
            Some(false) => None,
        })
    }

    async fn tell(&self, held: &Held) -> Result<Ended, sqlx::Error> {
        let (mut after, mut told, mut not_taken) = (String::new(), 0, 0);
        loop {
            let members: Vec<String> = sqlx::query_scalar(MEMBERS_TO_TELL)
                .bind(self.pace.of_the_last.as_secs_f64())
                .bind(&after)
                .bind(i64::from(self.pace.at_once))
                .bind(COMPANY_BANK_ACCOUNT_NUMBER)
                .fetch_all(&self.pool)
                .await?;
            for member in &members {
                if let Some(ended) = self.told_to_end(held, &mut told).await? {
                    return Ok(ended);
                }
                match self.members.tell_of_a_confirmed_account(member).await {
                    Told::Taken => told += 1,
                    Told::Unknown => {}
                    Told::NotTaken => not_taken += 1,
                    Told::NotAnswered => {
                        self.holds(held, told).await?;
                        return Ok(Ended::NotAnswered);
                    }
                }
            }
            let Some(last) = members.last() else {
                return Ok(
                    match (self.told_to_end(held, &mut told).await?, not_taken) {
                        (Some(ended), _) => ended,
                        (None, 0) => Ended::Done,
                        (None, members) => Ended::NotTaken(members),
                    },
                );
            };
            after.clone_from(last);
        }
    }

    pub async fn turn(&self) -> Result<Option<Ended>, sqlx::Error> {
        let Some(held) = self.take().await? else {
            return Ok(None);
        };
        let ended = match self.tell(&held).await {
            Ok(ended) => ended,
            Err(failure) => {
                let said: String = failure.to_string().chars().take(LONGEST_FAILURE).collect();
                if let Err(not_closed) = self.end(&held, "FAILED", Some(&said)).await {
                    warn!(run = held.run_id, error = %not_closed, "Could not close a failed run that tells membership-service of confirmed bank accounts, so it stays open until its lease is over");
                }
                return Err(failure);
            }
        };
        match ended {
            Ended::Done => {
                self.end(&held, "DONE", None).await?;
                info!(
                    run = held.run_id,
                    "Told membership-service of the bank accounts confirmed lately"
                );
            }
            Ended::Stopped => {
                self.end(&held, "STOPPED", None).await?;
                info!(
                    run = held.run_id,
                    "Stopped before membership-service was told of every bank account confirmed lately"
                );
            }
            Ended::NotTaken(members) => {
                let said = format!(
                    "membership-service did not take the notice of {members} members, and the run of the next slot tells again"
                );
                self.end(&held, "FAILED", Some(&said)).await?;
                warn!(run = held.run_id, members, "{said}");
            }
            Ended::NotAnswered => {
                self.end(&held, "FAILED", Some(NOT_ANSWERED)).await?;
                warn!(run = held.run_id, "{NOT_ANSWERED}");
            }
            Ended::LeaseLost => warn!(
                run = held.run_id,
                "Lost the lease of a run that tells membership-service of confirmed bank accounts, so the look after it goes on with the run"
            ),
        }
        Ok(Some(ended))
    }

    async fn end(
        &self,
        held: &Held,
        result: &str,
        failure: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(END)
            .bind(held.run_id)
            .bind(held.lease_id)
            .bind(result)
            .bind(failure)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

impl<M: Members + 'static> Job for AccountNotices<M> {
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
        AccountNotices::turn(self).await.map(|_| ())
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
