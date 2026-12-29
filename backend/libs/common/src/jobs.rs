mod admit;
mod control;
mod leased;
mod routes;
mod runner;
mod status;

use std::{future::Future, time::Duration};

use sqlx::PgConnection;
use time::OffsetDateTime;

pub use admit::{Admitted, admit};
pub use control::{Asked, Change, LONGEST_PAUSE, Refused, changes, pause, resume, run_now};
pub use leased::{Ending, Held as HeldRun, LeasedRuns};
pub use routes::{INVALID_REQUEST_KEY, REQUEST_KEY_REUSED, request_key, routes, routes_of_several};
pub use runner::{look, look_every};
pub use status::{LastRun, OVERDUE_AFTER, OpenRun, STALLED_AFTER, State, Status, status};

const NANOS_OF_A_SECOND: i128 = 1_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Definition {
    pub name: &'static str,
    pub schedule: Every,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Every {
    pub period: Duration,
    pub offset: Duration,
}

impl Every {
    pub fn slot_of(&self, at: OffsetDateTime) -> OffsetDateTime {
        let nanos = |duration: Duration| i128::try_from(duration.as_nanos()).unwrap_or(i128::MAX);
        let into = (at.unix_timestamp_nanos() - nanos(self.offset))
            .checked_rem_euclid(nanos(self.period))
            .unwrap_or(0);
        let into = time::Duration::new(
            i64::try_from(into / NANOS_OF_A_SECOND).unwrap_or(0),
            i32::try_from(into % NANOS_OF_A_SECOND).unwrap_or(0),
        );
        at.checked_sub(into).unwrap_or(at)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartedBy {
    Timer,
    Staff { change: i64 },
}

impl StartedBy {
    pub fn name(self) -> &'static str {
        match self {
            Self::Timer => "TIMER",
            Self::Staff { .. } => "STAFF",
        }
    }

    pub fn change(self) -> Option<i64> {
        match self {
            Self::Timer => None,
            Self::Staff { change } => Some(change),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Begun {
    pub by: StartedBy,
    pub at: OffsetDateTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Standing {
    pub open: bool,
    pub started_last: Option<OffsetDateTime>,
}

pub trait Job: Send + Sync + 'static {
    fn definition(&self) -> Definition;

    fn switched_on(&self) -> Option<bool> {
        None
    }

    fn standing(
        &self,
        holding_the_job: &mut PgConnection,
    ) -> impl Future<Output = Result<Standing, sqlx::Error>> + Send;

    fn begin(
        &self,
        holding_the_job: &mut PgConnection,
        begun: Begun,
    ) -> impl Future<Output = Result<bool, sqlx::Error>> + Send;

    fn ask_to_stop(
        &self,
        holding_the_job: &mut PgConnection,
        change: i64,
    ) -> impl Future<Output = Result<(), sqlx::Error>> + Send;

    fn turn(&self) -> impl Future<Output = Result<(), sqlx::Error>> + Send;

    fn open_run(
        &self,
        reading: &mut PgConnection,
    ) -> impl Future<Output = Result<Option<OpenRun>, sqlx::Error>> + Send;

    fn last_run(
        &self,
        reading: &mut PgConnection,
    ) -> impl Future<Output = Result<Option<LastRun>, sqlx::Error>> + Send;
}

const HOLD: &str = "SELECT job_name FROM scheduled_job WHERE job_name = $1 FOR UPDATE";

const READ_HELD: &str = "WITH clock AS MATERIALIZED (SELECT clock_timestamp() AS at) \
     SELECT clock.at, CASE WHEN job.paused_until > clock.at THEN job.paused_by_change END AS paused_by, \
         job.run_asked_by_change \
     FROM scheduled_job job CROSS JOIN clock WHERE job.job_name = $1";

#[derive(Clone, Copy, Debug, sqlx::FromRow)]
struct Held {
    at: OffsetDateTime,
    paused_by: Option<i64>,
    run_asked_by_change: Option<i64>,
}

async fn held(transaction: &mut PgConnection, job_name: &str) -> Result<Held, sqlx::Error> {
    sqlx::query(HOLD)
        .bind(job_name)
        .fetch_one(&mut *transaction)
        .await?;
    sqlx::query_as(READ_HELD)
        .bind(job_name)
        .fetch_one(&mut *transaction)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instant::parse;

    const HOUR: Duration = Duration::from_secs(60 * 60);

    fn at(text: &str) -> OffsetDateTime {
        parse(text).unwrap()
    }

    #[test]
    fn a_slot_starts_at_the_offset_after_each_whole_period_of_the_clock() {
        let on_the_hour = Every {
            period: HOUR,
            offset: Duration::ZERO,
        };
        let at_half_past = Every {
            period: HOUR,
            offset: Duration::from_secs(30 * 60),
        };
        let quarterly = Every {
            period: Duration::from_secs(15 * 60),
            offset: Duration::ZERO,
        };

        assert_eq!(
            on_the_hour.slot_of(at("2026-12-26T10:59:59.999999Z")),
            at("2026-12-26T10:00:00Z")
        );
        assert_eq!(
            on_the_hour.slot_of(at("2026-12-26T11:00:00Z")),
            at("2026-12-26T11:00:00Z")
        );
        assert_eq!(
            at_half_past.slot_of(at("2026-12-26T11:29:59Z")),
            at("2026-12-26T10:30:00Z")
        );
        assert_eq!(
            at_half_past.slot_of(at("2026-12-26T11:30:00Z")),
            at("2026-12-26T11:30:00Z")
        );
        assert_eq!(
            quarterly.slot_of(at("2026-12-26T11:44:10Z")),
            at("2026-12-26T11:30:00Z")
        );
        assert_eq!(
            on_the_hour.slot_of(at("1969-12-31T23:10:00Z")),
            at("1969-12-31T23:00:00Z")
        );
    }

    #[test]
    fn a_schedule_without_a_period_has_a_slot_of_its_own_at_every_instant() {
        let always = Every {
            period: Duration::ZERO,
            offset: Duration::ZERO,
        };
        let now = at("2026-12-26T11:44:10.000001Z");

        assert_eq!(always.slot_of(now), now);
    }

    #[test]
    fn the_row_of_a_job_is_locked_before_the_clock_is_read() {
        assert!(HOLD.ends_with("FOR UPDATE"));
        assert!(!HOLD.contains("clock_timestamp"));
        assert!(READ_HELD.contains("clock_timestamp()") && !READ_HELD.contains("now()"));
    }
}
