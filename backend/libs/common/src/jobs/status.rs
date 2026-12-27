use std::time::Duration;

use serde::{Serialize, Serializer};
use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;

use super::{Change, Definition, Job, READ_HELD, control::changed};
use crate::instant;

pub const STALLED_AFTER: Duration = Duration::from_secs(600);
pub const OVERDUE_AFTER: Duration = Duration::from_secs(600);

const PAUSE_OVER: &str = "SELECT least(pause.paused_until, (SELECT min(resume.changed_at) FROM scheduled_job_change resume \
         WHERE resume.job_name = pause.job_name AND resume.action = 'RESUME' AND resume.change_id > pause.change_id)) \
     FROM scheduled_job_change pause WHERE pause.job_name = $1 AND pause.action = 'PAUSE' \
     ORDER BY pause.change_id DESC LIMIT 1";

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

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LastRun {
    pub run_id: i64,
    #[serde(serialize_with = "instant_text")]
    pub started_at: OffsetDateTime,
    #[serde(serialize_with = "instant_text")]
    pub ended_at: OffsetDateTime,
    pub started_by: String,
    pub result: String,
    pub stopped: bool,
    pub failure: Option<String>,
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
    Overdue,
    Idle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub definition: Definition,
    pub read_at: OffsetDateTime,
    pub paused: Option<Change>,
    pub run_asked: Option<Change>,
    pub open_run: Option<OpenRun>,
    pub last_run: Option<LastRun>,
    pub started_last: Option<OffsetDateTime>,
    pub pause_over_at: Option<OffsetDateTime>,
}

impl Status {
    pub fn states(&self) -> Vec<State> {
        let overdue = self.overdue_slot().map(|_| State::Overdue);
        let of_the_run = match &self.open_run {
            Some(run) if run.stop_asked_by_change.is_some() => Some(State::Stopping),
            Some(run) if run.leased_until.is_some_and(|until| until > self.read_at) => {
                Some(State::Running)
            }
            Some(run) if run.moved_at + STALLED_AFTER <= self.read_at => Some(State::Stalled),
            Some(_) => Some(State::Waiting),
            None if self.run_asked.is_some() => Some(State::RunAsked),
            None if self.paused.is_some() || overdue.is_some() => None,
            None => Some(State::Idle),
        };
        self.paused
            .iter()
            .map(|_| State::Paused)
            .chain(of_the_run)
            .chain(overdue)
            .collect()
    }

    pub fn overdue_slot(&self) -> Option<OffsetDateTime> {
        let schedule = self.definition.schedule;
        let slot = schedule.slot_of(self.read_at);
        let no_start_was_turned_away = self.paused.is_none()
            && self.open_run.is_none()
            && self.pause_over_at.is_none_or(|over| over <= slot)
            && self
                .last_run
                .as_ref()
                .is_none_or(|run| run.ended_at <= slot);
        let late = slot + OVERDUE_AFTER.min(schedule.period / 2) <= self.read_at
            && self.started_last.is_some_and(|started| started < slot);
        (no_start_was_turned_away && late).then_some(slot)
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
    let last_run = job.last_run(&mut reading).await?;
    let started_last = job.standing(&mut reading).await?.started_last;
    let pause_over_at = sqlx::query_scalar(PAUSE_OVER)
        .bind(definition.name)
        .fetch_optional(&mut *reading)
        .await?
        .flatten();
    reading.commit().await?;
    Ok(Status {
        definition,
        read_at: held.at,
        paused,
        run_asked,
        open_run,
        last_run,
        started_last,
        pause_over_at,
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
            last_run: None,
            started_last: None,
            pause_over_at: None,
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

    fn ended(started_at: &str, ended_at: &str) -> LastRun {
        LastRun {
            run_id: 8,
            started_at: at(started_at),
            ended_at: at(ended_at),
            started_by: "TIMER".to_owned(),
            result: "DONE".to_owned(),
            stopped: false,
            failure: None,
        }
    }

    fn after_a_run(started_at: &str, ended_at: &str) -> Status {
        Status {
            last_run: Some(ended(started_at, ended_at)),
            started_last: Some(at(started_at)),
            ..standing(false, false, None)
        }
    }

    fn read_at(status: Status, now: &str) -> Status {
        Status {
            read_at: at(now),
            ..status
        }
    }

    const SLOT: &str = "2026-12-26T09:30:00Z";
    const LATE: &str = "2026-12-26T09:40:00Z";

    #[test]
    fn a_slot_whose_run_did_not_start_ten_minutes_into_it_is_overdue() {
        let ran_a_slot_ago = || after_a_run("2026-12-26T08:30:01Z", "2026-12-26T08:30:09Z");

        assert_eq!(
            read_at(ran_a_slot_ago(), "2026-12-26T09:39:59.999999Z").overdue_slot(),
            None
        );
        let late = read_at(ran_a_slot_ago(), LATE);
        assert_eq!(late.overdue_slot(), Some(at(SLOT)));
        assert_eq!(late.states(), [State::Overdue]);
        let asked = Status {
            run_asked: Some(change("RUN_NOW")),
            ..late
        };
        assert_eq!(asked.states(), [State::RunAsked, State::Overdue]);
    }

    #[test]
    fn a_slot_of_ten_minutes_whose_run_did_not_start_in_its_first_half_is_overdue() {
        let mut ran_a_slot_ago = after_a_run("2026-12-26T09:20:01Z", "2026-12-26T09:20:09Z");
        ran_a_slot_ago.definition.schedule = Every {
            period: Duration::from_secs(600),
            offset: Duration::ZERO,
        };

        assert_eq!(
            read_at(ran_a_slot_ago.clone(), "2026-12-26T09:34:59.999999Z").overdue_slot(),
            None
        );
        let late = read_at(ran_a_slot_ago, "2026-12-26T09:35:00Z");
        assert_eq!(late.overdue_slot(), Some(at(SLOT)));
        assert_eq!(late.states(), [State::Overdue]);
    }

    #[test]
    fn a_slot_that_no_start_could_have_taken_is_not_overdue() {
        let ran_a_slot_ago = || after_a_run("2026-12-26T08:30:01Z", "2026-12-26T08:30:09Z");
        let late = |status: Status| read_at(status, LATE);
        let never_ran = late(standing(false, false, None));
        let paused = late(Status {
            paused: Some(change("PAUSE")),
            ..ran_a_slot_ago()
        });
        let open = late(Status {
            open_run: Some(run("2026-12-26T08:30:02Z", None, false)),
            ..ran_a_slot_ago()
        });
        let staff_ran_in_the_slot =
            late(after_a_run("2026-12-26T09:31:00Z", "2026-12-26T09:31:05Z"));
        let a_run_ended_in_the_slot = late(after_a_run(
            "2026-12-26T08:30:01Z",
            "2026-12-26T09:30:00.000001Z",
        ));
        let a_run_ended_as_the_slot_began = late(after_a_run("2026-12-26T08:30:01Z", SLOT));
        let a_pause_ended_in_the_slot = late(Status {
            pause_over_at: Some(at("2026-12-26T09:35:00Z")),
            ..ran_a_slot_ago()
        });
        let a_pause_ended_before_the_slot = late(Status {
            pause_over_at: Some(at(SLOT)),
            ..ran_a_slot_ago()
        });

        assert_eq!(never_ran.overdue_slot(), None);
        assert_eq!(never_ran.states(), [State::Idle]);
        assert_eq!(paused.overdue_slot(), None);
        assert_eq!(open.overdue_slot(), None);
        assert_eq!(staff_ran_in_the_slot.overdue_slot(), None);
        assert_eq!(a_run_ended_in_the_slot.overdue_slot(), None);
        assert_eq!(a_run_ended_as_the_slot_began.overdue_slot(), Some(at(SLOT)));
        assert_eq!(a_pause_ended_in_the_slot.overdue_slot(), None);
        assert_eq!(a_pause_ended_before_the_slot.overdue_slot(), Some(at(SLOT)));
    }

    #[test]
    fn the_next_slot_begins_a_period_after_the_slot_of_now() {
        assert_eq!(
            standing(false, false, None).next_slot(),
            at("2026-12-26T10:30:00Z")
        );
    }

    #[test]
    fn the_last_run_is_written_with_its_instants_as_text_and_the_names_of_the_api() {
        assert_eq!(
            serde_json::to_value(ended("2026-12-26T08:30:01Z", "2026-12-26T08:30:09.500Z"))
                .unwrap(),
            serde_json::json!({
                "runId": 8,
                "startedAt": "2026-12-26T08:30:01Z",
                "endedAt": "2026-12-26T08:30:09.500Z",
                "startedBy": "TIMER",
                "result": "DONE",
                "stopped": false,
                "failure": null
            })
        );
    }

    #[test]
    fn the_states_are_written_in_capitals() {
        assert_eq!(
            serde_json::to_value([State::RunAsked, State::Overdue, State::Idle]).unwrap(),
            serde_json::json!(["RUN_ASKED", "OVERDUE", "IDLE"])
        );
    }
}
