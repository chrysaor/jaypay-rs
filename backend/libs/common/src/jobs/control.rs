use std::time::Duration;

use sqlx::{FromRow, PgConnection, PgPool};
use time::OffsetDateTime;

use super::{Job, held};
use crate::{
    instant::rounded_to_micros,
    paging::{Listed, Page},
    staff::StaffReason,
};

pub const LONGEST_PAUSE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

macro_rules! change {
    () => {
        "change_id, job_name, action, request_key, staff, reason_code, reason, reference, paused_until, \
         withdrew_change, changed_at"
    };
}

const SAID_BEFORE: &str = concat!(
    "SELECT ",
    change!(),
    " FROM scheduled_job_change WHERE job_name = $1 AND request_key = $2"
);

const CHANGED: &str = concat!(
    "SELECT ",
    change!(),
    " FROM scheduled_job_change WHERE change_id = $1"
);

const RECORD: &str = concat!(
    "INSERT INTO scheduled_job_change \
         (job_name, action, request_key, staff, reason_code, reason, reference, paused_until, withdrew_change) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING ",
    change!()
);

const PAUSED: &str = "UPDATE scheduled_job SET paused_until = $2, paused_by_change = $3, run_asked_by_change = NULL \
     WHERE job_name = $1";

const RESUMED: &str =
    "UPDATE scheduled_job SET paused_until = NULL, paused_by_change = NULL WHERE job_name = $1";

const RUN_ASKED: &str = "UPDATE scheduled_job SET run_asked_by_change = $2 WHERE job_name = $1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Pause,
    Resume,
    RunNow,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Self::Pause => "PAUSE",
            Self::Resume => "RESUME",
            Self::RunNow => "RUN_NOW",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Asked<'a> {
    pub request_key: &'a str,
    pub reason: &'a StaffReason,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Change {
    pub change_id: i64,
    pub job_name: String,
    pub action: String,
    pub request_key: String,
    pub staff: String,
    pub reason_code: String,
    pub reason: String,
    pub reference: Option<String>,
    pub paused_until: Option<OffsetDateTime>,
    pub withdrew_change: Option<i64>,
    pub changed_at: OffsetDateTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    Paused,
    Running,
    NotPaused,
    PauseDoesNotEndWithinSevenDays,
    KeyOfAnotherRequest,
}

type Answer = Result<Change, Refused>;

pub(super) async fn changed(reader: &mut PgConnection, change: i64) -> Result<Change, sqlx::Error> {
    sqlx::query_as(CHANGED).bind(change).fetch_one(reader).await
}

const CHANGES: &str = concat!(
    "SELECT ",
    change!(),
    " FROM scheduled_job_change WHERE job_name = $1 AND ($2::bigint IS NULL OR change_id < $2) \
     ORDER BY change_id DESC LIMIT $3"
);

pub async fn changes(
    pool: &PgPool,
    job_name: &str,
    page: &Page,
) -> Result<Listed<Change>, sqlx::Error> {
    let found: Vec<Change> = sqlx::query_as(CHANGES)
        .bind(job_name)
        .bind(page.before)
        .bind(page.one_more())
        .fetch_all(pool)
        .await?;
    Ok(page.cut(found, |change| change.change_id))
}

struct Request<'a> {
    job_name: &'a str,
    action: Action,
    asked: Asked<'a>,
    paused_until: Option<OffsetDateTime>,
}

impl Request<'_> {
    async fn said_before(
        &self,
        transaction: &mut PgConnection,
    ) -> Result<Option<Answer>, sqlx::Error> {
        let before: Option<Change> = sqlx::query_as(SAID_BEFORE)
            .bind(self.job_name)
            .bind(self.asked.request_key)
            .fetch_optional(transaction)
            .await?;
        let reason = self.asked.reason;
        Ok(before.map(|before| {
            let the_same = before.action == self.action.name()
                && before.staff == reason.staff
                && before.reason_code == reason.code
                && before.reason == reason.note
                && before.reference == reason.reference
                && before.paused_until == self.paused_until;
            if the_same {
                Ok(before)
            } else {
                Err(Refused::KeyOfAnotherRequest)
            }
        }))
    }

    async fn record(
        &self,
        transaction: &mut PgConnection,
        withdrew: Option<i64>,
    ) -> Result<Change, sqlx::Error> {
        let reason = self.asked.reason;
        sqlx::query_as(RECORD)
            .bind(self.job_name)
            .bind(self.action.name())
            .bind(self.asked.request_key)
            .bind(&reason.staff)
            .bind(reason.code)
            .bind(&reason.note)
            .bind(&reason.reference)
            .bind(self.paused_until)
            .bind(withdrew)
            .fetch_one(transaction)
            .await
    }
}

pub async fn pause<J: Job>(
    pool: &PgPool,
    job: &J,
    asked: Asked<'_>,
    until: OffsetDateTime,
) -> Result<Answer, sqlx::Error> {
    let until = rounded_to_micros(until);
    let request = Request {
        job_name: job.definition().name,
        action: Action::Pause,
        asked,
        paused_until: Some(until),
    };
    let mut transaction = pool.begin().await?;
    let held = held(&mut transaction, request.job_name).await?;
    if let Some(said) = request.said_before(&mut transaction).await? {
        return Ok(said);
    }
    if until <= held.at || until > held.at + LONGEST_PAUSE {
        return Ok(Err(Refused::PauseDoesNotEndWithinSevenDays));
    }
    let change = request
        .record(&mut transaction, held.run_asked_by_change)
        .await?;
    sqlx::query(PAUSED)
        .bind(request.job_name)
        .bind(until)
        .bind(change.change_id)
        .execute(&mut *transaction)
        .await?;
    job.ask_to_stop(&mut transaction, change.change_id).await?;
    transaction.commit().await?;
    Ok(Ok(change))
}

pub async fn resume<J: Job>(
    pool: &PgPool,
    job: &J,
    asked: Asked<'_>,
) -> Result<Answer, sqlx::Error> {
    let request = Request {
        job_name: job.definition().name,
        action: Action::Resume,
        asked,
        paused_until: None,
    };
    let mut transaction = pool.begin().await?;
    let held = held(&mut transaction, request.job_name).await?;
    if let Some(said) = request.said_before(&mut transaction).await? {
        return Ok(said);
    }
    if held.paused_by.is_none() {
        return Ok(Err(Refused::NotPaused));
    }
    let change = request.record(&mut transaction, None).await?;
    sqlx::query(RESUMED)
        .bind(request.job_name)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(Ok(change))
}

pub async fn run_now<J: Job>(
    pool: &PgPool,
    job: &J,
    asked: Asked<'_>,
) -> Result<Answer, sqlx::Error> {
    let request = Request {
        job_name: job.definition().name,
        action: Action::RunNow,
        asked,
        paused_until: None,
    };
    let mut transaction = pool.begin().await?;
    let held = held(&mut transaction, request.job_name).await?;
    if let Some(said) = request.said_before(&mut transaction).await? {
        return Ok(said);
    }
    if held.paused_by.is_some() {
        return Ok(Err(Refused::Paused));
    }
    if job.standing(&mut transaction).await?.open {
        return Ok(Err(Refused::Running));
    }
    if let Some(waiting) = held.run_asked_by_change {
        return Ok(Ok(changed(&mut transaction, waiting).await?));
    }
    let change = request.record(&mut transaction, None).await?;
    sqlx::query(RUN_ASKED)
        .bind(request.job_name)
        .bind(change.change_id)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(Ok(change))
}
