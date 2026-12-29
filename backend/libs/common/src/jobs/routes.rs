use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State as Held},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use time::OffsetDateTime;
use tracing::{error, info};

use super::{
    Asked, Change, Job, LastRun, OpenRun, Refused, State, Status, changes, pause, resume, run_now,
    status,
};
use crate::{
    body::{self, Sent},
    database,
    error::{Refusal, default_error},
    instant,
    paging::Page,
    staff::{self, ReasonSent, StaffReason},
};

pub const LONGEST_REQUEST_KEY: usize = 100;

const JOB_NOT_FOUND: Refusal = Refusal {
    error: "JOB_NOT_FOUND",
    message: "This service runs no scheduled job with this name. Read the jobs again.",
};

pub const INVALID_REQUEST_KEY: Refusal = Refusal {
    error: "INVALID_REQUEST_KEY",
    message: "Send requestKey, 1 to 100 characters, the same for each try of one action.",
};

const INVALID_PAUSE_UNTIL: Refusal = Refusal {
    error: "INVALID_PAUSE_UNTIL",
    message: "Send until, the instant the pause ends, like 2026-12-27T09:00:00Z.",
};

const PAUSE_TOO_LONG: Refusal = Refusal {
    error: "PAUSE_TOO_LONG",
    message: "A pause ends after now and at most seven days from now, so nothing changed. Send another until.",
};

const JOB_PAUSED: Refusal = Refusal {
    error: "JOB_PAUSED",
    message: "The job is paused, so no run was asked for. Resume it first.",
};

const JOB_RUNNING: Refusal = Refusal {
    error: "JOB_RUNNING",
    message: "A run of the job is open, so no other run was asked for. Ask again once it ended.",
};

const JOB_NOT_PAUSED: Refusal = Refusal {
    error: "JOB_NOT_PAUSED",
    message: "The job is not paused, so nothing changed. A pause whose end has passed is over by itself.",
};

pub const REQUEST_KEY_REUSED: Refusal = Refusal {
    error: "REQUEST_KEY_REUSED",
    message: "This requestKey was sent with another action, reason, staff member or end of the pause. Send a new key for a new action.",
};

struct Desk<J> {
    pool: PgPool,
    jobs: Vec<J>,
}

#[derive(Clone, Copy)]
enum Action {
    Pause,
    Resume,
    RunNow,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeShown {
    change_id: i64,
    action: String,
    request_key: String,
    staff: Option<String>,
    reason_code: String,
    reason: String,
    reference: Option<String>,
    paused_until: Option<String>,
    withdrew_change: Option<i64>,
    changed_at: String,
}

impl ChangeShown {
    fn of(change: Change, names_staff: bool) -> Self {
        Self {
            change_id: change.change_id,
            action: change.action,
            request_key: change.request_key,
            staff: names_staff.then_some(change.staff),
            reason_code: change.reason_code,
            reason: change.reason,
            reference: change.reference,
            paused_until: change.paused_until.map(instant::text),
            withdrew_change: change.withdrew_change,
            changed_at: instant::text(change.changed_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JobShown {
    name: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    switched_on: Option<bool>,
    period_seconds: u64,
    offset_seconds: u64,
    states: Vec<State>,
    read_at: String,
    next_slot_at: String,
    paused: Option<ChangeShown>,
    run_asked: Option<ChangeShown>,
    open_run: Option<OpenRun>,
    last_run: Option<LastRun>,
    overdue_slot_at: Option<String>,
}

impl JobShown {
    fn of(status: Status, switched_on: Option<bool>, names_staff: bool) -> Self {
        let schedule = status.definition.schedule;
        Self {
            name: status.definition.name,
            switched_on,
            period_seconds: schedule.period.as_secs(),
            offset_seconds: schedule.offset.as_secs(),
            states: status.states(),
            read_at: instant::text(status.read_at),
            next_slot_at: instant::text(status.next_slot()),
            overdue_slot_at: status.overdue_slot().map(instant::text),
            paused: status
                .paused
                .map(|change| ChangeShown::of(change, names_staff)),
            run_asked: status
                .run_asked
                .map(|change| ChangeShown::of(change, names_staff)),
            open_run: status.open_run,
            last_run: status.last_run,
        }
    }
}

#[derive(Serialize)]
struct Jobs {
    jobs: Vec<JobShown>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Changes {
    changes: Vec<ChangeShown>,
    next_before: Option<i64>,
}

#[derive(Serialize)]
struct Acted {
    change: ChangeShown,
    job: JobShown,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActionSent {
    #[serde(default)]
    request_key: Sent<String>,
    #[serde(default)]
    until: Sent<String>,
    #[serde(default)]
    reason: Sent<String>,
    #[serde(default)]
    reason_code: Sent<String>,
    #[serde(default)]
    reference: Sent<String>,
}

pub fn routes<J: Job>(under: &str, pool: PgPool, job: J) -> Router {
    routes_of_several(under, pool, vec![job])
}

pub fn routes_of_several<J: Job>(under: &str, pool: PgPool, jobs: Vec<J>) -> Router {
    let one = format!("{under}/jobs/{{name}}");
    Router::new()
        .route(&format!("{under}/jobs"), get(listed::<J>))
        .route(&one, get(shown::<J>))
        .route(&format!("{one}/changes"), get(changes_of::<J>))
        .route(&format!("{one}/pause"), post(paused::<J>))
        .route(&format!("{one}/resume"), post(resumed::<J>))
        .route(&format!("{one}/run-now"), post(asked_to_run::<J>))
        .with_state(Arc::new(Desk { pool, jobs }))
}

fn unavailable(failure: &sqlx::Error, path: &str) -> Response {
    database::noted(failure);
    error!(error = %failure, path, "A scheduled job could not be read or changed");
    default_error(StatusCode::SERVICE_UNAVAILABLE, path)
}

impl<J: Job> Desk<J> {
    fn named(&self, name: &str) -> Result<&J, Box<Response>> {
        self.jobs
            .iter()
            .find(|job| job.definition().name == name)
            .ok_or_else(|| Box::new(JOB_NOT_FOUND.answer(StatusCode::NOT_FOUND)))
    }

    async fn job(&self, job: &J, names_staff: bool, path: &str) -> Result<JobShown, Box<Response>> {
        match status(&self.pool, job).await {
            Ok(status) => Ok(JobShown::of(status, job.switched_on(), names_staff)),
            Err(failure) => Err(Box::new(unavailable(&failure, path))),
        }
    }
}

async fn listed<J: Job>(Held(desk): Held<Arc<Desk<J>>>, uri: Uri, headers: HeaderMap) -> Response {
    let names_staff = staff::names_staff(&headers);
    let mut jobs = Vec::with_capacity(desk.jobs.len());
    for job in &desk.jobs {
        match desk.job(job, names_staff, uri.path()).await {
            Ok(job) => jobs.push(job),
            Err(answer) => return *answer,
        }
    }
    Json(Jobs { jobs }).into_response()
}

async fn shown<J: Job>(
    Held(desk): Held<Arc<Desk<J>>>,
    Path(name): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let job = match desk.named(&name) {
        Ok(job) => job,
        Err(answer) => return *answer,
    };
    match desk
        .job(job, staff::names_staff(&headers), uri.path())
        .await
    {
        Ok(job) => Json(job).into_response(),
        Err(answer) => *answer,
    }
}

async fn changes_of<J: Job>(
    Held(desk): Held<Arc<Desk<J>>>,
    Path(name): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if let Err(answer) = desk.named(&name) {
        return *answer;
    }
    let page = match Page::asked(&query) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    match changes(&desk.pool, &name, &page).await {
        Ok(listed) => {
            let names_staff = staff::names_staff(&headers);
            Json(Changes {
                changes: listed
                    .items
                    .into_iter()
                    .map(|change| ChangeShown::of(change, names_staff))
                    .collect(),
                next_before: listed.next_before,
            })
            .into_response()
        }
        Err(failure) => unavailable(&failure, uri.path()),
    }
}

pub fn request_key(sent: Sent<String>) -> Option<String> {
    sent.read().ok().flatten().filter(|key| {
        !key.trim().is_empty()
            && key.chars().count() <= LONGEST_REQUEST_KEY
            && !key.chars().any(char::is_control)
    })
}

fn pause_until(sent: Sent<String>) -> Option<OffsetDateTime> {
    sent.read()
        .ok()
        .flatten()
        .and_then(|until| instant::parse(until.trim()))
}

fn refused(refused: Refused) -> Response {
    match refused {
        Refused::Paused => JOB_PAUSED.answer(StatusCode::CONFLICT),
        Refused::Running => JOB_RUNNING.answer(StatusCode::CONFLICT),
        Refused::NotPaused => JOB_NOT_PAUSED.answer(StatusCode::CONFLICT),
        Refused::PauseDoesNotEndWithinSevenDays => PAUSE_TOO_LONG.answer(StatusCode::BAD_REQUEST),
        Refused::KeyOfAnotherRequest => REQUEST_KEY_REUSED.answer(StatusCode::CONFLICT),
    }
}

struct Read<'a, J> {
    job: &'a J,
    by: StaffReason,
    request_key: String,
    until: Sent<String>,
}

fn read<'a, J: Job>(
    desk: &'a Desk<J>,
    name: &str,
    path: &str,
    headers: &HeaderMap,
    sent: &Bytes,
) -> Result<Read<'a, J>, Box<Response>> {
    let sent: ActionSent =
        body::read(headers, sent).map_err(|refused| Box::new(refused.answer(path)))?;
    let job = desk.named(name)?;
    let reason = ReasonSent {
        reason: sent.reason,
        reason_code: sent.reason_code,
        reference: sent.reference,
    };
    let by = staff::staff_reason(reason, headers)?;
    let request_key = request_key(sent.request_key)
        .ok_or_else(|| Box::new(INVALID_REQUEST_KEY.answer(StatusCode::BAD_REQUEST)))?;
    Ok(Read {
        job,
        by,
        request_key,
        until: sent.until,
    })
}

async fn acted<J: Job>(
    desk: &Desk<J>,
    action: Action,
    name: &str,
    path: &str,
    headers: &HeaderMap,
    sent: &Bytes,
) -> Response {
    let read = match read(desk, name, path, headers, sent) {
        Ok(read) => read,
        Err(answer) => return *answer,
    };
    let asked = Asked {
        request_key: &read.request_key,
        reason: &read.by,
    };
    let answered = match action {
        Action::Pause => {
            let Some(until) = pause_until(read.until) else {
                return INVALID_PAUSE_UNTIL.answer(StatusCode::BAD_REQUEST);
            };
            pause(&desk.pool, read.job, asked, until).await
        }
        Action::Resume => resume(&desk.pool, read.job, asked).await,
        Action::RunNow => run_now(&desk.pool, read.job, asked).await,
    };
    let change = match answered {
        Ok(Ok(change)) => change,
        Ok(Err(why)) => {
            info!(job = name, staff = read.by.staff, refused = ?why, "An action of staff on a scheduled job was refused");
            return refused(why);
        }
        Err(failure) => return unavailable(&failure, path),
    };
    info!(
        job = name,
        action = change.action,
        change_id = change.change_id,
        staff = change.staff,
        "A staff member acted on a scheduled job"
    );
    match desk.job(read.job, true, path).await {
        Ok(job) => Json(Acted {
            change: ChangeShown::of(change, true),
            job,
        })
        .into_response(),
        Err(answer) => *answer,
    }
}

async fn paused<J: Job>(
    Held(desk): Held<Arc<Desk<J>>>,
    Path(name): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    acted(&desk, Action::Pause, &name, uri.path(), &headers, &sent).await
}

async fn resumed<J: Job>(
    Held(desk): Held<Arc<Desk<J>>>,
    Path(name): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    acted(&desk, Action::Resume, &name, uri.path(), &headers, &sent).await
}

async fn asked_to_run<J: Job>(
    Held(desk): Held<Arc<Desk<J>>>,
    Path(name): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    acted(&desk, Action::RunNow, &name, uri.path(), &headers, &sent).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(value: &str) -> Sent<String> {
        #[derive(Deserialize)]
        struct Body {
            #[serde(default)]
            value: Sent<String>,
        }
        serde_json::from_str::<Body>(value).unwrap().value
    }

    #[test]
    fn a_request_key_is_one_to_a_hundred_characters_and_holds_no_control_character() {
        let long = |length: usize| format!(r#"{{"value":"{}"}}"#, "k".repeat(length));

        assert_eq!(
            request_key(sent(r#"{"value":" asked once "}"#)).as_deref(),
            Some(" asked once ")
        );
        assert_eq!(
            request_key(sent(&long(100))).map(|key| key.len()),
            Some(100)
        );
        for refused in [
            long(101),
            r#"{}"#.to_owned(),
            r#"{"value":null}"#.to_owned(),
            r#"{"value":""}"#.to_owned(),
            r#"{"value":"  "}"#.to_owned(),
            r#"{"value":7}"#.to_owned(),
            r#"{"value":"a\u0000b"}"#.to_owned(),
        ] {
            assert_eq!(request_key(sent(&refused)), None, "{refused}");
        }
    }

    #[test]
    fn the_end_of_a_pause_is_an_instant_with_its_offset() {
        assert_eq!(
            pause_until(sent(r#"{"value":"2026-12-27T18:00:00+09:00"}"#)),
            instant::parse("2026-12-27T09:00:00Z")
        );
        for refused in [
            r#"{}"#,
            r#"{"value":null}"#,
            r#"{"value":"2026-12-27"}"#,
            r#"{"value":"2026-12-27T09:00:00"}"#,
            r#"{"value":7}"#,
        ] {
            assert_eq!(pause_until(sent(refused)), None, "{refused}");
        }
    }

    #[test]
    fn each_refusal_of_an_action_has_a_code_of_its_own() {
        let answered = |why| refused(why).status();

        assert_eq!(answered(Refused::Paused), StatusCode::CONFLICT);
        assert_eq!(answered(Refused::Running), StatusCode::CONFLICT);
        assert_eq!(answered(Refused::NotPaused), StatusCode::CONFLICT);
        assert_eq!(answered(Refused::KeyOfAnotherRequest), StatusCode::CONFLICT);
        assert_eq!(
            answered(Refused::PauseDoesNotEndWithinSevenDays),
            StatusCode::BAD_REQUEST
        );
        let codes = [
            JOB_PAUSED,
            JOB_RUNNING,
            JOB_NOT_PAUSED,
            REQUEST_KEY_REUSED,
            PAUSE_TOO_LONG,
        ]
        .map(|refusal| refusal.error);
        let apart = std::collections::BTreeSet::from(codes);
        assert_eq!(apart.len(), codes.len());
    }
}
