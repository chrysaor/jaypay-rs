use jaypay_common::jobs::{Begun, Definition, Job, LastRun, OpenRun, Standing};
use sqlx::PgConnection;

use super::{
    batch_payouts::BatchPayouts, first_payout_accounts::FirstPayoutAccounts,
    ledger_pass::LedgerPass,
};

pub enum Scheduled {
    Check(Box<LedgerPass>),
    Payouts(BatchPayouts),
    FirstAccounts(Box<FirstPayoutAccounts>),
}

impl From<FirstPayoutAccounts> for Scheduled {
    fn from(accounts: FirstPayoutAccounts) -> Self {
        Self::FirstAccounts(Box::new(accounts))
    }
}

impl From<LedgerPass> for Scheduled {
    fn from(check: LedgerPass) -> Self {
        Self::Check(Box::new(check))
    }
}

impl From<BatchPayouts> for Scheduled {
    fn from(payouts: BatchPayouts) -> Self {
        Self::Payouts(payouts)
    }
}

macro_rules! of_the_job {
    ($scheduled:expr, $job:ident => $asked:expr) => {
        match $scheduled {
            Self::Check($job) => $asked,
            Self::Payouts($job) => $asked,
            Self::FirstAccounts($job) => $asked,
        }
    };
}

impl Job for Scheduled {
    fn definition(&self) -> Definition {
        of_the_job!(self, job => job.definition())
    }

    fn switched_on(&self) -> Option<bool> {
        of_the_job!(self, job => job.switched_on())
    }

    async fn standing(&self, holding_the_job: &mut PgConnection) -> Result<Standing, sqlx::Error> {
        of_the_job!(self, job => job.standing(holding_the_job).await)
    }

    async fn begin(
        &self,
        holding_the_job: &mut PgConnection,
        begun: Begun,
    ) -> Result<bool, sqlx::Error> {
        of_the_job!(self, job => job.begin(holding_the_job, begun).await)
    }

    async fn ask_to_stop(
        &self,
        holding_the_job: &mut PgConnection,
        change: i64,
    ) -> Result<(), sqlx::Error> {
        of_the_job!(self, job => job.ask_to_stop(holding_the_job, change).await)
    }

    async fn turn(&self) -> Result<(), sqlx::Error> {
        match self {
            Self::Check(job) => Job::turn(job.as_ref()).await,
            Self::Payouts(job) => Job::turn(job).await,
            Self::FirstAccounts(job) => Job::turn(job.as_ref()).await,
        }
    }

    async fn open_run(&self, reading: &mut PgConnection) -> Result<Option<OpenRun>, sqlx::Error> {
        of_the_job!(self, job => job.open_run(reading).await)
    }

    async fn last_run(&self, reading: &mut PgConnection) -> Result<Option<LastRun>, sqlx::Error> {
        of_the_job!(self, job => job.last_run(reading).await)
    }
}
