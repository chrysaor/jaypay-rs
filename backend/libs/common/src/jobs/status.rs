use std::time::Duration;

use serde::{Serialize, Serializer};
use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;

use super::{Change, Definition, Job, READ_HELD, control::changed};
use crate::instant;

pub const STALLED_AFTER: Duration = Duration::from_secs(600);

const READ_AT_ONCE: &str = "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY";

fn instant_text<S: Serializer>(at: &OffsetDateTime, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(&instant::text(*at))
}

fn instant_text_or_none<S: Serializer>(
    at: &Option<OffsetDateTime>,
    to: S,
) -> Result<S::Ok, S::Error> {
    match at {
        Some(at) => instant_text(at, to),
        None => to.serialize_none(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRun {
    pub run_id: i64,
    #[serde(serialize_with = "instant_text")]
    pub started_at: OffsetDateTime,
    pub started_by: String,
    #[serde(serialize_with = "instant_text")]
    pub moved_at: OffsetDateTime,
    pub stop_asked_by_change: Option<i64>,
    pub leased_by: Option<String>,
    #[serde(serialize_with = "instant_text_or_none")]
    pub leased_until: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum State {
    Paused,
    Stopping,
    Running,
    Waiting,
    Stalled,
    RunAsked,
    Idle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub definition: Definition,
    pub read_at: OffsetDateTime,
    pub paused: Option<Change>,
    pub run_asked: Option<Change>,
    pub open_run: Option<OpenRun>,
}

impl Status {
    pub fn states(&self) -> Vec<State> {
        let of_the_run = match &self.open_run {
            Some(run) if run.stop_asked_by_change.is_some() => Some(State::Stopping),
            Some(run) if run.leased_until.is_some_and(|until| until > self.read_at) => {
                Some(State::Running)
            }
            Some(run) if run.moved_at + STALLED_AFTER <= self.read_at => Some(State::Stalled),
            Some(_) => Some(State::Waiting),
            None if self.run_asked.is_some() => Some(State::RunAsked),
            None if self.paused.is_some() => None,
            None => Some(State::Idle),
        };
        self.paused
            .iter()
            .map(|_| State::Paused)
            .chain(of_the_run)
            .collect()
    }

    pub fn next_slot(&self) -> OffsetDateTime {
        let schedule = self.definition.schedule;
        schedule.slot_of(self.read_at) + schedule.period
    }
}

pub async fn status<J: Job>(pool: &PgPool, job: &J) -> Result<Status, sqlx::Error> {
    let definition = job.definition();
    let mut reading = pool.begin().await?;
    sqlx::query(READ_AT_ONCE).execute(&mut *reading).await?;
    let held: super::Held = sqlx::query_as(READ_HELD)
        .bind(definition.name)
        .fetch_one(&mut *reading)
        .await?;
    let paused = match held.paused_by {
        Some(change) => Some(changed(&mut reading, change).await?),
        None => None,
    };
    let run_asked = match held.run_asked_by_change {
        Some(change) => Some(changed(&mut reading, change).await?),
        None => None,
    };
    let open_run = job.open_run(&mut reading).await?;
    reading.commit().await?;
    Ok(Status {
        definition,
        read_at: held.at,
        paused,
        run_asked,
        open_run,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{instant::parse, jobs::Every};

    const NOW: &str = "2026-12-26T10:20:00Z";

    fn at(text: &str) -> OffsetDateTime {
        parse(text).unwrap()
    }

    fn change(action: &str) -> Change {
        Change {
            change_id: 3,
            job_name: "check".to_owned(),
            action: action.to_owned(),
            request_key: "asked-once".to_owned(),
            staff: "operator-kim".to_owned(),
            reason_code: "OTHER".to_owned(),
            reason: "Looked".to_owned(),
            reference: None,
            paused_until: None,
            withdrew_change: None,
            changed_at: at(NOW),
        }
    }

    fn run(moved_at: &str, leased_until: Option<&str>, stop_asked: bool) -> OpenRun {
        OpenRun {
            run_id: 9,
            started_at: at("2026-12-26T10:00:01Z"),
            started_by: "TIMER".to_owned(),
            moved_at: at(moved_at),
            stop_asked_by_change: stop_asked.then_some(3),
            leased_by: leased_until.map(|_| "a".to_owned()),
            leased_until: leased_until.map(at),
        }
    }

    fn standing(paused: bool, run_asked: bool, open_run: Option<OpenRun>) -> Status {
        Status {
            definition: Definition {
                name: "check",
                schedule: Every {
                    period: Duration::from_secs(60 * 60),
                    offset: Duration::from_secs(30 * 60),
                },
            },
            read_at: at(NOW),
            paused: paused.then(|| change("PAUSE")),
            run_asked: run_asked.then(|| change("RUN_NOW")),
            open_run,
        }
    }

    #[test]
    fn a_job_is_told_by_its_pause_and_by_what_its_open_run_does() {
        use State::*;
        let leased = || run("2026-12-26T10:19:00Z", Some("2026-12-26T10:24:00Z"), false);
        let lease_over = || run("2026-12-26T10:19:00Z", Some(NOW), false);
        let released = || run("2026-12-26T10:10:01Z", None, false);
        let long_still = || run("2026-12-26T10:10:00Z", None, false);
        let asked_to_stop = || run("2026-12-26T10:00:02Z", Some("2026-12-26T10:24:00Z"), true);

        assert_eq!(standing(false, false, None).states(), [Idle]);
        assert_eq!(standing(false, true, None).states(), [RunAsked]);
        assert_eq!(standing(true, false, None).states(), [Paused]);
        assert_eq!(standing(false, false, Some(leased())).states(), [Running]);
        assert_eq!(
            standing(false, false, Some(lease_over())).states(),
            [Waiting]
        );
        assert_eq!(standing(false, false, Some(released())).states(), [Waiting]);
        assert_eq!(
            standing(false, false, Some(long_still())).states(),
            [Stalled]
        );
        assert_eq!(
            standing(false, false, Some(asked_to_stop())).states(),
            [Stopping]
        );
        assert_eq!(
            standing(true, false, Some(asked_to_stop())).states(),
            [Paused, Stopping]
        );
        assert_eq!(
            standing(true, false, Some(leased())).states(),
            [Paused, Running]
        );
    }

    #[test]
    fn the_next_slot_begins_a_period_after_the_slot_of_now() {
        assert_eq!(
            standing(false, false, None).next_slot(),
            at("2026-12-26T10:30:00Z")
        );
    }

    #[test]
    fn the_states_are_written_in_capitals() {
        assert_eq!(
            serde_json::to_value([State::RunAsked, State::Idle]).unwrap(),
            serde_json::json!(["RUN_ASKED", "IDLE"])
        );
    }
}
