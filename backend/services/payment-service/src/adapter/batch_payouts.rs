use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};

use jaypay_business_zone::BusinessZone;
use jaypay_common::jobs::{
    Begun, Definition, Ending, Every, HeldRun as Lease, Job, LastRun, LeasedRuns, OpenRun, Standing,
};
use sqlx::{PgConnection, PgPool};
use tokio::{sync::Mutex, time::Instant};
use tracing::{error, info, warn};

use super::metrics::SettlementRuns;
use crate::{
    Payments,
    application::{HeldRun, SettlementRun, StoreFailed},
};

pub const JOB: &str = "pay-merchants-by-batch";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    pub every: Every,
    pub lease: Duration,
    pub renewed_every: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            every: Every {
                period: Duration::from_secs(300),
                offset: Duration::ZERO,
            },
            lease: Duration::from_secs(360),
            renewed_every: Duration::from_secs(5),
        }
    }
}

#[derive(Clone)]
pub struct BatchPayouts {
    payments: Arc<Payments>,
    zone: BusinessZone,
    runs: LeasedRuns,
    pace: Pace,
    outcomes: SettlementRuns,
}

struct Holding<'a> {
    runs: &'a LeasedRuns,
    lease: Lease,
    renewed_every: Duration,
    looked: Mutex<Option<(Instant, Look)>>,
    recorded: AtomicU64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    GoesOn,
    StopAsked,
    LeaseLost,
}

impl Holding<'_> {
    async fn look(&self, renewed_every: Duration) -> Result<Look, StoreFailed> {
        let mut looked = self.looked.lock().await;
        if let Some((at, look)) = *looked
            && (look != Look::GoesOn || at.elapsed() < renewed_every)
        {
            return Ok(look);
        }
        let look = match self
            .runs
            .stop_asked_while_held(&self.lease, self.recorded.swap(0, Relaxed))
            .await
            .map_err(|failure| {
                error!(error = %failure, "The lease of the run that pays merchants by batch was not renewed");
                StoreFailed
            })? {
            None => Look::LeaseLost,
            Some(true) => Look::StopAsked,
            Some(false) => Look::GoesOn,
        };
        *looked = Some((Instant::now(), look));
        Ok(look)
    }
}

impl HeldRun for Holding<'_> {
    async fn goes_on(&self) -> Result<bool, StoreFailed> {
        Ok(self.look(self.renewed_every).await? == Look::GoesOn)
    }

    fn recorded_payouts(&self, payouts: usize) {
        self.recorded
            .fetch_add(u64::try_from(payouts).unwrap_or(u64::MAX), Relaxed);
    }
}

fn ending(run: SettlementRun) -> Ending<'static> {
    match run {
        SettlementRun::NothingToPay
        | SettlementRun::NotAPayoutTime
        | SettlementRun::PayoutsStopped
        | SettlementRun::PaidOut => Ending::Done,
        SettlementRun::Stopped => Ending::Stopped,
        failed => Ending::Failed(failed.as_str()),
    }
}

impl BatchPayouts {
    pub fn new(
        payments: Arc<Payments>,
        pool: PgPool,
        zone: BusinessZone,
        instance: String,
        pace: Pace,
        outcomes: SettlementRuns,
    ) -> Self {
        Self {
            payments,
            zone,
            runs: LeasedRuns::new(pool, JOB, pace.every, instance, pace.lease),
            pace,
            outcomes,
        }
    }

    pub async fn turn(&self) -> Result<Option<SettlementRun>, sqlx::Error> {
        let Some(lease) = self.runs.take().await? else {
            return Ok(None);
        };
        let holding = Holding {
            runs: &self.runs,
            lease,
            renewed_every: self.pace.renewed_every,
            looked: Mutex::default(),
            recorded: AtomicU64::new(0),
        };
        let run = self
            .payments
            .pay_merchants_by_batch(&self.zone, &holding)
            .await
            .unwrap_or(SettlementRun::StoreFailed);
        self.outcomes.count(run);
        if matches!(holding.look(Duration::ZERO).await, Ok(Look::LeaseLost)) {
            warn!(
                run = lease.run_id,
                "Lost the lease of a run that pays merchants by batch, so the look after it goes on with the run"
            );
            return Ok(Some(run));
        }
        self.runs.end(&lease, ending(run)).await?;
        info!(
            run = lease.run_id,
            outcome = run.as_str(),
            "A run that pays merchants by batch ended"
        );
        Ok(Some(run))
    }
}

impl Job for BatchPayouts {
    fn definition(&self) -> Definition {
        Definition {
            name: JOB,
            schedule: self.pace.every,
        }
    }

    fn switched_on(&self) -> Option<bool> {
        Some(self.payments.pays_by_batch())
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
        BatchPayouts::turn(self).await.map(|_| ())
    }

    async fn open_run(&self, reading: &mut PgConnection) -> Result<Option<OpenRun>, sqlx::Error> {
        self.runs.open_run(reading).await
    }

    async fn last_run(&self, reading: &mut PgConnection) -> Result<Option<LastRun>, sqlx::Error> {
        self.runs.last_run(reading).await
    }
}
