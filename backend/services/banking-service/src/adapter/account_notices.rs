use std::time::Duration;

use jaypay_common::jobs::{
    Begun, Definition, Ending, Every, HeldRun, Job, LastRun, LeasedRuns, OpenRun, Standing,
};
use sqlx::{PgConnection, PgPool};
use tracing::{info, warn};

use crate::{
    COMPANY_BANK_ACCOUNT_NUMBER,
    application::{Members, Told},
};

pub const JOB: &str = "tell-of-confirmed-bank-accounts";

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
    runs: LeasedRuns,
    pace: Pace,
}

impl<M: Members> AccountNotices<M> {
    pub fn new(pool: PgPool, members: M, instance: String, pace: Pace) -> Self {
        Self {
            runs: LeasedRuns::new(pool.clone(), JOB, pace.every, instance, pace.lease),
            pool,
            members,
            pace,
        }
    }

    async fn told_to_end(
        &self,
        held: &HeldRun,
        told: &mut u64,
    ) -> Result<Option<Ended>, sqlx::Error> {
        Ok(
            match self
                .runs
                .stop_asked_while_held(held, std::mem::take(told))
                .await?
            {
                None => Some(Ended::LeaseLost),
                Some(true) => Some(Ended::Stopped),
                Some(false) => None,
            },
        )
    }

    async fn tell(&self, held: &HeldRun) -> Result<Ended, sqlx::Error> {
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
                        self.runs.stop_asked_while_held(held, told).await?;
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
        let Some(held) = self.runs.take().await? else {
            return Ok(None);
        };
        let ended = match self.tell(&held).await {
            Ok(ended) => ended,
            Err(failure) => {
                let said = failure.to_string();
                if let Err(not_closed) = self.runs.end(&held, Ending::Failed(&said)).await {
                    warn!(run = held.run_id, error = %not_closed, "Could not close a failed run that tells membership-service of confirmed bank accounts, so it stays open until its lease is over");
                }
                return Err(failure);
            }
        };
        match ended {
            Ended::Done => {
                self.runs.end(&held, Ending::Done).await?;
                info!(
                    run = held.run_id,
                    "Told membership-service of the bank accounts confirmed lately"
                );
            }
            Ended::Stopped => {
                self.runs.end(&held, Ending::Stopped).await?;
                info!(
                    run = held.run_id,
                    "Stopped before membership-service was told of every bank account confirmed lately"
                );
            }
            Ended::NotTaken(members) => {
                let said = format!(
                    "membership-service did not take the notice of {members} members, and the run of the next slot tells again"
                );
                self.runs.end(&held, Ending::Failed(&said)).await?;
                warn!(run = held.run_id, members, "{said}");
            }
            Ended::NotAnswered => {
                self.runs.end(&held, Ending::Failed(NOT_ANSWERED)).await?;
                warn!(run = held.run_id, "{NOT_ANSWERED}");
            }
            Ended::LeaseLost => warn!(
                run = held.run_id,
                "Lost the lease of a run that tells membership-service of confirmed bank accounts, so the look after it goes on with the run"
            ),
        }
        Ok(Some(ended))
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
        self.runs.standing(holding_the_job).await
    }

    async fn begin(
        &self,
        holding_the_job: &mut PgConnection,
        begun: Begun,
    ) -> Result<bool, sqlx::Error> {
        self.runs.begin(holding_the_job, begun).await
    }

    async fn ask_to_stop(
        &self,
        holding_the_job: &mut PgConnection,
        change: i64,
    ) -> Result<(), sqlx::Error> {
        self.runs.ask_to_stop(holding_the_job, change).await
    }

    async fn turn(&self) -> Result<(), sqlx::Error> {
        AccountNotices::turn(self).await.map(|_| ())
    }

    async fn open_run(&self, reading: &mut PgConnection) -> Result<Option<OpenRun>, sqlx::Error> {
        self.runs.open_run(reading).await
    }

    async fn last_run(&self, reading: &mut PgConnection) -> Result<Option<LastRun>, sqlx::Error> {
        self.runs.last_run(reading).await
    }
}
