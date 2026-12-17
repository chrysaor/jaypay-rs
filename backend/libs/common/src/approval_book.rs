use std::{
    collections::HashMap,
    fmt,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{MetricType, gauge::ConstGauge},
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Row, Transaction, pool::PoolConnection, postgres::PgRow};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tracing::{info, warn};

use crate::{
    approval::{self, AloneToday, Approval, ApprovalRefused, Needed, Tiers, Why},
    body, database,
    error::{Refusal, default_error},
    http_client::HttpClient,
    metrics::Metrics,
    paging::{self, Page},
    staff::{StaffReason, staff_reason},
};

const LISTED_AT_MOST: i64 = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalStatus {
    Waiting,
    Approved,
    CarriedOut,
    Refused,
    Cancelled,
    Expired,
    Overtaken,
}

impl ApprovalStatus {
    pub const ALL: [Self; 7] = [
        Self::Waiting,
        Self::Approved,
        Self::CarriedOut,
        Self::Refused,
        Self::Cancelled,
        Self::Expired,
        Self::Overtaken,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "WAITING",
            Self::Approved => "APPROVED",
            Self::CarriedOut => "CARRIED_OUT",
            Self::Refused => "REFUSED",
            Self::Cancelled => "CANCELLED",
            Self::Expired => "EXPIRED",
            Self::Overtaken => "OVERTAKEN",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.as_str() == name)
    }

    pub fn open(self) -> bool {
        matches!(self, Self::Waiting | Self::Approved)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewApproval {
    pub action: &'static str,
    pub subject: String,
    pub amount: i64,
    pub needed: Needed,
    pub why: Why,
    pub reason: StaffReason,
    pub detail: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub decision: String,
    pub staff: Option<String>,
    pub reason_code: Option<String>,
    pub reason: Option<String>,
    pub reference: Option<String>,
    pub decided_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub id: i64,
    pub action: String,
    pub subject: String,
    pub amount: i64,
    pub needed: Needed,
    pub why: Why,
    pub requested_by: String,
    pub reason_code: String,
    pub reason: String,
    pub reference: String,
    pub detail: Value,
    pub status: ApprovalStatus,
    pub outcome: Option<String>,
    pub requested_at: OffsetDateTime,
    pub decisions: Vec<Decision>,
}

impl ApprovalRequest {
    pub fn approvals(&self) -> Vec<Approval> {
        self.decisions
            .iter()
            .filter(|decision| decision.decision.starts_with("APPROVED"))
            .filter_map(|decision| {
                decision.staff.as_ref().map(|staff| Approval {
                    staff: staff.clone(),
                    as_admin: decision.decision == "APPROVED_AS_ADMIN",
                })
            })
            .collect()
    }

    pub fn requester(&self) -> StaffReason {
        StaffReason {
            code: crate::staff::REASON_CODES
                .into_iter()
                .find(|code| *code == self.reason_code)
                .unwrap_or("OTHER"),
            note: self.reason.clone(),
            reference: Some(self.reference.clone()),
            staff: self.requested_by.clone(),
        }
    }

    pub fn carried_by(&self) -> StaffReason {
        let approvers: Vec<&str> = self
            .decisions
            .iter()
            .filter(|decision| decision.decision.starts_with("APPROVED"))
            .filter_map(|decision| decision.staff.as_deref())
            .collect();
        let named = format!(" (approval {} by {})", self.id, approvers.join(", "));
        let room = crate::staff::LONGEST_REASON.saturating_sub(named.chars().count());
        let note: String = self.reason.chars().take(room).collect();
        StaffReason {
            note: format!("{note}{named}"),
            ..self.requester()
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Opened {
    Waiting(Box<ApprovalRequest>),
    AlreadyOpen(i64),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Approved {
    StillWaiting(Box<ApprovalRequest>),
    Ready(Box<ApprovalRequest>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum DecisionRefused {
    NotFound,
    NotWaiting(ApprovalStatus),
    OwnRequest,
    AlreadyApproved,
    NotTheRequester,
    StoreFailed,
}

impl From<sqlx::Error> for DecisionRefused {
    fn from(error: sqlx::Error) -> Self {
        database::noted(&error);
        warn!(error = %error, "the approval book failed");
        Self::StoreFailed
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CarriedOut {
    Done(String),
    Overtaken(String),
    NotYet(String),
}

pub trait CarryOut: Send + Sync + 'static {
    fn carry_out(&self, request: &ApprovalRequest) -> impl Future<Output = CarriedOut> + Send;

    fn still_fits(&self, request: &ApprovalRequest) -> impl Future<Output = Option<bool>> + Send;
}

macro_rules! columns {
    () => {
        "approval_id, action, subject, amount, needed, why, requested_by, reason_code, reason, reference, detail, status, outcome, requested_at"
    };
}

#[derive(Clone)]
pub struct ApprovalBook {
    pool: PgPool,
}

fn instant(at: OffsetDateTime) -> String {
    at.format(&Rfc3339).unwrap_or_default()
}

fn request_of(row: &PgRow) -> Result<ApprovalRequest, sqlx::Error> {
    let named = |column: &str, parsed: Option<()>| {
        parsed.ok_or_else(|| sqlx::Error::ColumnDecode {
            index: column.to_owned(),
            source: format!("approval_request.{column} holds an unknown value").into(),
        })
    };
    let needed: String = row.try_get("needed")?;
    let why: String = row.try_get("why")?;
    let status: String = row.try_get("status")?;
    let needed_of = Needed::parse(&needed);
    let why_of = Why::parse(&why);
    let status_of = ApprovalStatus::parse(&status);
    named("needed", needed_of.map(|_| ()))?;
    named("why", why_of.map(|_| ()))?;
    named("status", status_of.map(|_| ()))?;
    Ok(ApprovalRequest {
        id: row.try_get("approval_id")?,
        action: row.try_get("action")?,
        subject: row.try_get("subject")?,
        amount: row.try_get("amount")?,
        needed: needed_of.unwrap_or(Needed::SecondPerson),
        why: why_of.unwrap_or(Why::Amount),
        requested_by: row.try_get("requested_by")?,
        reason_code: row.try_get("reason_code")?,
        reason: row.try_get("reason")?,
        reference: row.try_get("reference")?,
        detail: row.try_get("detail")?,
        status: status_of.unwrap_or(ApprovalStatus::Waiting),
        outcome: row.try_get("outcome")?,
        requested_at: row.try_get("requested_at")?,
        decisions: Vec::new(),
    })
}

async fn decisions_of(
    executor: &mut sqlx::PgConnection,
    request: &mut ApprovalRequest,
) -> Result<(), sqlx::Error> {
    let rows = sqlx::query(
        "SELECT decision, staff, reason_code, reason, reference, decided_at \
         FROM approval_decision WHERE approval_id = $1 ORDER BY decision_id",
    )
    .bind(request.id)
    .fetch_all(executor)
    .await?;
    request.decisions = rows
        .iter()
        .map(decision_of)
        .collect::<Result<_, sqlx::Error>>()?;
    Ok(())
}

fn decision_of(row: &PgRow) -> Result<Decision, sqlx::Error> {
    Ok(Decision {
        decision: row.try_get("decision")?,
        staff: row.try_get("staff")?,
        reason_code: row.try_get("reason_code")?,
        reason: row.try_get("reason")?,
        reference: row.try_get("reference")?,
        decided_at: instant(row.try_get("decided_at")?),
    })
}

fn names_of(statuses: &[ApprovalStatus]) -> Vec<&'static str> {
    statuses.iter().map(|status| status.as_str()).collect()
}

async fn decide(
    executor: &mut sqlx::PgConnection,
    approval_id: i64,
    decision: &str,
    by: Option<&StaffReason>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO approval_decision (approval_id, decision, staff, reason_code, reason, reference) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(approval_id)
    .bind(decision)
    .bind(by.map(|by| by.staff.as_str()))
    .bind(by.map(|by| by.code))
    .bind(by.map(|by| by.note.as_str()))
    .bind(by.and_then(|by| by.reference.as_deref()))
    .execute(executor)
    .await?;
    Ok(())
}

pub async fn open_in(
    connection: &mut sqlx::PgConnection,
    new: &NewApproval,
) -> Result<Opened, sqlx::Error> {
    let row = sqlx::query(concat!(
        "INSERT INTO approval_request (action, subject, amount, needed, why, requested_by, reason_code, reason, reference, detail, status) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'WAITING') \
         ON CONFLICT (subject) WHERE status IN ('WAITING', 'APPROVED') DO NOTHING RETURNING ",
        columns!()
    ))
    .bind(new.action)
    .bind(&new.subject)
    .bind(new.amount)
    .bind(new.needed.as_str())
    .bind(new.why.as_str())
    .bind(&new.reason.staff)
    .bind(new.reason.code)
    .bind(&new.reason.note)
    .bind(new.reason.reference.as_deref().unwrap_or_default())
    .bind(&new.detail)
    .fetch_optional(&mut *connection)
    .await?;
    let Some(row) = row else {
        let open: i64 = sqlx::query_scalar(
            "SELECT approval_id FROM approval_request WHERE subject = $1 AND status IN ('WAITING', 'APPROVED')",
        )
        .bind(&new.subject)
        .fetch_one(&mut *connection)
        .await?;
        return Ok(Opened::AlreadyOpen(open));
    };
    let mut request = request_of(&row)?;
    decide(&mut *connection, request.id, "REQUESTED", Some(&new.reason)).await?;
    decisions_of(&mut *connection, &mut request).await?;
    Ok(Opened::Waiting(Box::new(request)))
}

pub async fn carried_out_in(
    connection: &mut sqlx::PgConnection,
    approval_id: i64,
    outcome: &str,
) -> Result<bool, sqlx::Error> {
    let ended = sqlx::query(
        "UPDATE approval_request SET status = 'CARRIED_OUT', outcome = $2, ended_at = now() \
         WHERE approval_id = $1 AND status = 'APPROVED'",
    )
    .bind(approval_id)
    .bind(outcome)
    .execute(&mut *connection)
    .await?
    .rows_affected()
        == 1;
    if ended {
        decide(connection, approval_id, "CARRIED_OUT", None).await?;
    }
    Ok(ended)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenCounts {
    pub waiting: i64,
    pub oldest_waiting_seconds: i64,
    pub approved: i64,
    pub oldest_approved_seconds: i64,
}

impl ApprovalBook {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn connection(&self) -> Result<PoolConnection<Postgres>, sqlx::Error> {
        self.pool.acquire().await.inspect_err(database::noted)
    }

    async fn begin(&self) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        self.pool.begin().await.inspect_err(database::noted)
    }

    pub async fn open(&self, new: &NewApproval) -> Result<Opened, sqlx::Error> {
        let mut transaction = self.begin().await?;
        let opened = open_in(&mut transaction, new).await?;
        transaction.commit().await?;
        if let Opened::Waiting(request) = &opened {
            info!(
                approval_id = request.id,
                action = request.action,
                subject = request.subject,
                amount = request.amount,
                needed = request.needed.as_str(),
                why = request.why.as_str(),
                staff = request.requested_by,
                "An action of staff on money waits for approval"
            );
        }
        Ok(opened)
    }

    pub async fn open_on(&self, subject: &str) -> Result<Option<i64>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT approval_id FROM approval_request \
             WHERE subject = $1 AND status IN ('WAITING', 'APPROVED')",
        )
        .bind(subject)
        .fetch_optional(&mut *self.connection().await?)
        .await
    }

    pub async fn find(&self, approval_id: i64) -> Result<Option<ApprovalRequest>, sqlx::Error> {
        let mut connection = self.connection().await?;
        let row = sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM approval_request WHERE approval_id = $1"
        ))
        .bind(approval_id)
        .fetch_optional(&mut *connection)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let mut request = request_of(&row)?;
        decisions_of(&mut connection, &mut request).await?;
        Ok(Some(request))
    }

    pub async fn listed(
        &self,
        statuses: &[ApprovalStatus],
    ) -> Result<Vec<ApprovalRequest>, sqlx::Error> {
        self.listed_up_to(statuses, LISTED_AT_MOST).await
    }

    pub async fn listed_up_to(
        &self,
        statuses: &[ApprovalStatus],
        limit: i64,
    ) -> Result<Vec<ApprovalRequest>, sqlx::Error> {
        self.listed_before(statuses, None, limit).await
    }

    pub async fn listed_before(
        &self,
        statuses: &[ApprovalStatus],
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ApprovalRequest>, sqlx::Error> {
        let mut connection = self.connection().await?;
        let rows = sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM approval_request WHERE status = ANY($1) AND ($2::bigint IS NULL OR approval_id < $2) \
             ORDER BY approval_id DESC LIMIT $3"
        ))
        .bind(names_of(statuses))
        .bind(before)
        .bind(limit)
        .fetch_all(&mut *connection)
        .await?;
        let mut requests = rows.iter().map(request_of).collect::<Result<Vec<_>, _>>()?;
        let decided = sqlx::query(
            "SELECT approval_id, decision, staff, reason_code, reason, reference, decided_at \
             FROM approval_decision WHERE approval_id = ANY($1) ORDER BY decision_id",
        )
        .bind(
            requests
                .iter()
                .map(|request| request.id)
                .collect::<Vec<_>>(),
        )
        .fetch_all(&mut *connection)
        .await?;
        let mut decisions: HashMap<i64, Vec<Decision>> = HashMap::new();
        for row in &decided {
            decisions
                .entry(row.try_get("approval_id")?)
                .or_default()
                .push(decision_of(row)?);
        }
        for request in &mut requests {
            request.decisions = decisions.remove(&request.id).unwrap_or_default();
        }
        Ok(requests)
    }

    pub async fn count_in(&self, statuses: &[ApprovalStatus]) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar("SELECT count(*) FROM approval_request WHERE status = ANY($1)")
            .bind(names_of(statuses))
            .fetch_one(&mut *self.connection().await?)
            .await
    }

    async fn locked(
        transaction: &mut Transaction<'_, Postgres>,
        approval_id: i64,
    ) -> Result<ApprovalRequest, DecisionRefused> {
        let row = sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM approval_request WHERE approval_id = $1 FOR UPDATE"
        ))
        .bind(approval_id)
        .fetch_optional(&mut **transaction)
        .await?
        .ok_or(DecisionRefused::NotFound)?;
        let mut request = request_of(&row)?;
        decisions_of(transaction, &mut request).await?;
        Ok(request)
    }

    pub async fn approve(
        &self,
        approval_id: i64,
        by: &StaffReason,
        as_admin: bool,
    ) -> Result<Approved, DecisionRefused> {
        let mut transaction = self.begin().await?;
        let mut request = Self::locked(&mut transaction, approval_id).await?;
        if request.status != ApprovalStatus::Waiting {
            return Err(DecisionRefused::NotWaiting(request.status));
        }
        approval::may_approve(&request.requested_by, &request.approvals(), &by.staff).map_err(
            |refused| match refused {
                ApprovalRefused::OwnRequest => DecisionRefused::OwnRequest,
                ApprovalRefused::AlreadyApproved => DecisionRefused::AlreadyApproved,
            },
        )?;
        let decision = if as_admin {
            "APPROVED_AS_ADMIN"
        } else {
            "APPROVED"
        };
        decide(&mut transaction, approval_id, decision, Some(by)).await?;
        decisions_of(&mut transaction, &mut request).await?;
        let ready =
            approval::satisfied(request.needed, &request.requested_by, &request.approvals());
        if ready {
            sqlx::query(
                "UPDATE approval_request SET status = 'APPROVED', approved_at = now() WHERE approval_id = $1",
            )
            .bind(approval_id)
            .execute(&mut *transaction)
            .await?;
            request.status = ApprovalStatus::Approved;
        }
        transaction.commit().await?;
        info!(
            approval_id,
            staff = by.staff,
            as_admin,
            ready,
            "A staff member approved an action of staff on money"
        );
        Ok(if ready {
            Approved::Ready(Box::new(request))
        } else {
            Approved::StillWaiting(Box::new(request))
        })
    }

    pub async fn end_waiting(
        &self,
        approval_id: i64,
        by: &StaffReason,
        status: ApprovalStatus,
    ) -> Result<ApprovalRequest, DecisionRefused> {
        let mut transaction = self.begin().await?;
        let mut request = Self::locked(&mut transaction, approval_id).await?;
        if request.status != ApprovalStatus::Waiting {
            return Err(DecisionRefused::NotWaiting(request.status));
        }
        let by_requester = by.staff.trim() == request.requested_by.trim();
        match status {
            ApprovalStatus::Cancelled if !by_requester => {
                return Err(DecisionRefused::NotTheRequester);
            }
            ApprovalStatus::Refused if by_requester => return Err(DecisionRefused::OwnRequest),
            _ => {}
        }
        sqlx::query(
            "UPDATE approval_request SET status = $2, ended_at = now() WHERE approval_id = $1",
        )
        .bind(approval_id)
        .bind(status.as_str())
        .execute(&mut *transaction)
        .await?;
        decide(&mut transaction, approval_id, status.as_str(), Some(by)).await?;
        decisions_of(&mut transaction, &mut request).await?;
        transaction.commit().await?;
        request.status = status;
        info!(
            approval_id,
            staff = by.staff,
            status = status.as_str(),
            "A staff member ended an action of staff on money that waited for approval"
        );
        Ok(request)
    }

    pub async fn carried_out(&self, approval_id: i64, outcome: &str) -> Result<bool, sqlx::Error> {
        let mut transaction = self.begin().await?;
        let ended = carried_out_in(&mut transaction, approval_id, outcome).await?;
        transaction.commit().await?;
        Ok(ended)
    }

    pub async fn overtaken(&self, approval_id: i64, why: &str) -> Result<bool, sqlx::Error> {
        let mut transaction = self.begin().await?;
        let ended = sqlx::query(
            "UPDATE approval_request SET status = 'OVERTAKEN', outcome = $2, ended_at = now() \
             WHERE approval_id = $1 AND status IN ('WAITING', 'APPROVED')",
        )
        .bind(approval_id)
        .bind(why)
        .execute(&mut *transaction)
        .await?
        .rows_affected()
            == 1;
        if ended {
            decide(&mut transaction, approval_id, "OVERTAKEN", None).await?;
        }
        transaction.commit().await?;
        if ended {
            info!(
                approval_id,
                why, "An action of staff on money that waited for approval was overtaken"
            );
        }
        Ok(ended)
    }

    pub async fn expire(&self, waits_at_most: Duration) -> Result<Vec<i64>, sqlx::Error> {
        let mut transaction = self.begin().await?;
        let expired: Vec<i64> = sqlx::query_scalar(
            "UPDATE approval_request SET status = 'EXPIRED', ended_at = now() \
             WHERE status = 'WAITING' AND requested_at < now() - make_interval(secs => $1) \
             RETURNING approval_id",
        )
        .bind(waits_at_most.as_secs_f64())
        .fetch_all(&mut *transaction)
        .await?;
        for approval_id in &expired {
            decide(&mut transaction, *approval_id, "EXPIRED", None).await?;
        }
        transaction.commit().await?;
        for approval_id in &expired {
            info!(
                approval_id,
                "An action of staff on money waited for approval longer than allowed and expired"
            );
        }
        Ok(expired)
    }

    pub async fn counts(&self) -> Result<OpenCounts, sqlx::Error> {
        let row = sqlx::query(
            "SELECT count(*) FILTER (WHERE status = 'WAITING') AS waiting, \
                    coalesce(extract(epoch FROM now() - min(requested_at) FILTER (WHERE status = 'WAITING')), 0)::bigint AS oldest_waiting, \
                    count(*) FILTER (WHERE status = 'APPROVED') AS approved, \
                    coalesce(extract(epoch FROM now() - min(approved_at) FILTER (WHERE status = 'APPROVED')), 0)::bigint AS oldest_approved \
             FROM approval_request WHERE status IN ('WAITING', 'APPROVED')",
        )
        .fetch_one(&mut *self.connection().await?)
        .await?;
        Ok(OpenCounts {
            waiting: row.try_get("waiting")?,
            oldest_waiting_seconds: row.try_get::<i64, _>("oldest_waiting")?.max(0),
            approved: row.try_get("approved")?,
            oldest_approved_seconds: row.try_get::<i64, _>("oldest_approved")?.max(0),
        })
    }
}

pub const APPROVALS_OPEN: &str = "jaypay_approval_requests";
pub const APPROVALS_OPEN_HELP: &str = "Actions of staff on money without the bank, by status: WAITING waits for the approvals its amount needs, APPROVED is approved and not carried out yet";
pub const APPROVALS_OLDEST: &str = "jaypay_approval_oldest_age_seconds";
pub const APPROVALS_OLDEST_HELP: &str = "Seconds since the oldest WAITING request was made, or since the oldest APPROVED request was approved, 0 when none is";

#[derive(Clone, Debug, Default)]
pub struct ApprovalGauges(Arc<Mutex<Option<OpenCounts>>>);

impl ApprovalGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub fn report(&self, counts: OpenCounts) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(counts);
    }
}

impl Collector for ApprovalGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let Some(counts) = *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        else {
            return Ok(());
        };
        let mut open = encoder.encode_descriptor(
            APPROVALS_OPEN,
            APPROVALS_OPEN_HELP,
            None,
            MetricType::Gauge,
        )?;
        for (status, value) in [("WAITING", counts.waiting), ("APPROVED", counts.approved)] {
            ConstGauge::new(value).encode(open.encode_family(&[("status", status)])?)?;
        }
        let mut oldest = encoder.encode_descriptor(
            APPROVALS_OLDEST,
            APPROVALS_OLDEST_HELP,
            None,
            MetricType::Gauge,
        )?;
        for (status, value) in [
            ("WAITING", counts.oldest_waiting_seconds),
            ("APPROVED", counts.oldest_approved_seconds),
        ] {
            ConstGauge::new(value).encode(oldest.encode_family(&[("status", status)])?)?;
        }
        Ok(())
    }
}

pub struct Approvals<C> {
    pub book: ApprovalBook,
    pub carry: Arc<C>,
    pub gauges: ApprovalGauges,
    pub waits_at_most: Duration,
}

impl<C: CarryOut> Approvals<C> {
    pub async fn carry_out(&self, request: &ApprovalRequest) -> CarriedOut {
        let carried = self.carry.carry_out(request).await;
        let ended = match &carried {
            CarriedOut::Done(outcome) => self.book.carried_out(request.id, outcome).await,
            CarriedOut::Overtaken(why) => self.book.overtaken(request.id, why).await,
            CarriedOut::NotYet(why) => {
                warn!(
                    approval_id = request.id,
                    why,
                    "An approved action of staff on money is not carried out yet, the sweep tries it again"
                );
                Ok(false)
            }
        };
        if let Err(error) = ended {
            warn!(approval_id = request.id, error = %error, "the approval book did not end a carried out request");
        }
        carried
    }

    pub async fn sweep(&self) -> Result<(), sqlx::Error> {
        self.book.expire(self.waits_at_most).await?;
        for waiting in self.book.listed(&[ApprovalStatus::Waiting]).await? {
            if self.carry.still_fits(&waiting).await == Some(false) {
                self.book
                    .overtaken(waiting.id, "SUBJECT_LEFT_REVIEW")
                    .await?;
            }
        }
        for approved in self.book.listed(&[ApprovalStatus::Approved]).await? {
            self.carry_out(&approved).await;
        }
        self.gauges.report(self.book.counts().await?);
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalView {
    approval_id: i64,
    action: String,
    subject: String,
    amount: i64,
    needed: &'static str,
    why: &'static str,
    requested_by: String,
    reason_code: String,
    reason: String,
    reference: String,
    detail: Value,
    status: &'static str,
    outcome: Option<String>,
    requested_at: String,
    decisions: Vec<Decision>,
}

impl From<&ApprovalRequest> for ApprovalView {
    fn from(request: &ApprovalRequest) -> Self {
        Self {
            approval_id: request.id,
            action: request.action.clone(),
            subject: request.subject.clone(),
            amount: request.amount,
            needed: request.needed.as_str(),
            why: request.why.as_str(),
            requested_by: request.requested_by.clone(),
            reason_code: request.reason_code.clone(),
            reason: request.reason.clone(),
            reference: request.reference.clone(),
            detail: request.detail.clone(),
            status: request.status.as_str(),
            outcome: request.outcome.clone(),
            requested_at: instant(request.requested_at),
            decisions: request.decisions.clone(),
        }
    }
}

pub fn waiting_answer(request: &ApprovalRequest) -> Response {
    (StatusCode::ACCEPTED, Json(ApprovalView::from(request))).into_response()
}

pub const APPROVAL_ALREADY_OPEN: Refusal = Refusal {
    error: "APPROVAL_ALREADY_OPEN",
    message: "An action on this subject already waits for approval or is approved and not carried out yet. Approve, refuse or cancel it first.",
};

pub const EVIDENCE_REQUIRED: Refusal = Refusal {
    error: "REVIEW_REFERENCE_REQUIRED",
    message: "Send the reference of the evidence, 1 to 200 characters. An action on money without the bank needs it at every amount.",
};

fn refused(refused: DecisionRefused, path: &str) -> Response {
    match refused {
        DecisionRefused::NotFound => Refusal {
            error: "APPROVAL_NOT_FOUND",
            message: "No approval request has this id.",
        }
        .answer(StatusCode::NOT_FOUND),
        DecisionRefused::NotWaiting(_) => Refusal {
            error: "APPROVAL_NOT_WAITING",
            message: "This request no longer waits for approval, so nothing changed. Read it again to see how it ended.",
        }
        .answer(StatusCode::CONFLICT),
        DecisionRefused::OwnRequest => Refusal {
            error: "APPROVAL_OF_OWN_REQUEST",
            message: "Nobody approves or refuses their own request. Ask another staff member, or cancel it.",
        }
        .answer(StatusCode::FORBIDDEN),
        DecisionRefused::AlreadyApproved => Refusal {
            error: "ALREADY_APPROVED",
            message: "You already approved this request. It needs the approval of another staff member.",
        }
        .answer(StatusCode::CONFLICT),
        DecisionRefused::NotTheRequester => Refusal {
            error: "CANCEL_BY_ANOTHER",
            message: "Only the staff member who made the request cancels it. Refuse it instead.",
        }
        .answer(StatusCode::FORBIDDEN),
        DecisionRefused::StoreFailed => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
    }
}

fn decided_by(headers: &HeaderMap, body: &Bytes) -> Result<StaffReason, Box<Response>> {
    let sent = body::read(headers, body).map_err(|refused| Box::new(refused.answer("")))?;
    staff_reason(sent, headers)
}

pub const ROUTES: [(&str, &str); 5] = [
    ("GET", "/approvals"),
    ("POST", "/approvals/{approvalId}/approve"),
    ("POST", "/approvals/{approvalId}/approve-as-admin"),
    ("POST", "/approvals/{approvalId}/refuse"),
    ("POST", "/approvals/{approvalId}/cancel"),
];

pub fn routes<C: CarryOut>(prefix: &str, approvals: Arc<Approvals<C>>) -> Router {
    let [
        list_route,
        approve_route,
        admin_route,
        refuse_route,
        cancel_route,
    ] = ROUTES.map(|(_, path)| format!("{prefix}{path}"));
    Router::new()
        .route(&list_route, get(list::<C>))
        .route(&approve_route, post(approve::<C>))
        .route(&admin_route, post(approve_as_admin::<C>))
        .route(&refuse_route, post(refuse::<C>))
        .route(&cancel_route, post(cancel::<C>))
        .with_state(approvals)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ApprovalPage {
    approvals: Vec<ApprovalView>,
    next_before: Option<i64>,
}

async fn list<C: CarryOut>(
    State(approvals): State<Arc<Approvals<C>>>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let page = if paging::sends_no_page(&pairs) {
        None
    } else {
        match Page::asked(&pairs) {
            Ok(_) if pairs.iter().any(|(key, _)| key == "after") => {
                return paging::INVALID_PAGE.answer(StatusCode::BAD_REQUEST);
            }
            Ok(page) => Some(page),
            Err(refused) => return *refused,
        }
    };
    let status = pairs
        .iter()
        .find(|(key, _)| key == "status")
        .map(|(_, value)| value.as_str());
    let statuses = match status {
        None => vec![ApprovalStatus::Waiting, ApprovalStatus::Approved],
        Some(name) => match ApprovalStatus::parse(name) {
            Some(status) => vec![status],
            None => {
                return Refusal {
                    error: "INVALID_APPROVAL_STATUS",
                    message: "Send the status WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED or OVERTAKEN, or none for the open requests.",
                }
                .answer(StatusCode::BAD_REQUEST);
            }
        },
    };
    let found = match page {
        None => approvals.book.listed(&statuses).await,
        Some(page) => {
            approvals
                .book
                .listed_before(&statuses, page.before, page.one_more())
                .await
        }
    };
    let Ok(requests) = found else {
        return default_error(StatusCode::INTERNAL_SERVER_ERROR, "approvals");
    };
    if let Ok(counts) = approvals.book.counts().await {
        approvals.gauges.report(counts);
    }
    match page {
        None => Json(requests.iter().map(ApprovalView::from).collect::<Vec<_>>()).into_response(),
        Some(page) => {
            let listed = page.cut(requests, |request| request.id);
            Json(ApprovalPage {
                approvals: listed.items.iter().map(ApprovalView::from).collect(),
                next_before: listed.next_before,
            })
            .into_response()
        }
    }
}

async fn decided<C: CarryOut>(
    approvals: &Approvals<C>,
    approval_id: &str,
    headers: &HeaderMap,
    body: &Bytes,
    as_admin: bool,
) -> Response {
    let by = match decided_by(headers, body) {
        Ok(by) => by,
        Err(answer) => return *answer,
    };
    let Ok(approval_id) = approval_id.parse::<i64>() else {
        return refused(DecisionRefused::NotFound, "approvals");
    };
    match approvals.book.approve(approval_id, &by, as_admin).await {
        Ok(Approved::StillWaiting(request)) => waiting_answer(&request),
        Ok(Approved::Ready(request)) => {
            approvals.carry_out(&request).await;
            match approvals.book.find(approval_id).await {
                Ok(Some(now)) => Json(ApprovalView::from(&now)).into_response(),
                _ => Json(ApprovalView::from(&*request)).into_response(),
            }
        }
        Err(refusal) => refused(refusal, "approvals"),
    }
}

async fn approve<C: CarryOut>(
    State(approvals): State<Arc<Approvals<C>>>,
    Path(approval_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    decided(&approvals, &approval_id, &headers, &body, false).await
}

async fn approve_as_admin<C: CarryOut>(
    State(approvals): State<Arc<Approvals<C>>>,
    Path(approval_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    decided(&approvals, &approval_id, &headers, &body, true).await
}

async fn ended<C: CarryOut>(
    approvals: &Approvals<C>,
    approval_id: &str,
    headers: &HeaderMap,
    body: &Bytes,
    status: ApprovalStatus,
) -> Response {
    let by = match decided_by(headers, body) {
        Ok(by) => by,
        Err(answer) => return *answer,
    };
    let Ok(approval_id) = approval_id.parse::<i64>() else {
        return refused(DecisionRefused::NotFound, "approvals");
    };
    match approvals.book.end_waiting(approval_id, &by, status).await {
        Ok(request) => Json(ApprovalView::from(&request)).into_response(),
        Err(refusal) => refused(refusal, "approvals"),
    }
}

async fn refuse<C: CarryOut>(
    State(approvals): State<Arc<Approvals<C>>>,
    Path(approval_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    ended(
        &approvals,
        &approval_id,
        &headers,
        &body,
        ApprovalStatus::Refused,
    )
    .await
}

async fn cancel<C: CarryOut>(
    State(approvals): State<Arc<Approvals<C>>>,
    Path(approval_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    ended(
        &approvals,
        &approval_id,
        &headers,
        &body,
        ApprovalStatus::Cancelled,
    )
    .await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    ActAlone,
    NeedsApproval(Needed, Why),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AloneAction<'a> {
    pub staff: &'a str,
    pub amount: i64,
    pub service: &'a str,
    pub action: &'a str,
    pub subject: &'a str,
}

pub trait AloneBook: Send + Sync {
    fn record_alone(
        &self,
        action: &AloneAction<'_>,
        limit: i64,
    ) -> impl Future<Output = AloneToday> + Send;
}

pub async fn gate(tiers: Tiers, book: &impl AloneBook, action: &AloneAction<'_>) -> Gate {
    if tiers.by_amount(action.amount) != Needed::Alone {
        let (needed, why) = tiers.needed(action.amount, AloneToday::Total(0));
        return Gate::NeedsApproval(needed, why);
    }
    let today = book.record_alone(action, tiers.alone_daily_limit()).await;
    match tiers.needed(action.amount, today) {
        (Needed::Alone, _) => Gate::ActAlone,
        (needed, why) => Gate::NeedsApproval(needed, why),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AloneRequest<'a> {
    staff: &'a str,
    amount: i64,
    service: &'a str,
    action: &'a str,
    subject: &'a str,
    limit: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AloneAnswer {
    pub recorded: bool,
    pub total_before: i64,
}

#[derive(Clone)]
pub struct HttpAloneBook {
    client: HttpClient,
    base: Url,
}

impl HttpAloneBook {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }
}

pub const ALONE_ROUTE: &str = "/ledger/staff-alone-actions";

impl AloneBook for HttpAloneBook {
    async fn record_alone(&self, action: &AloneAction<'_>, limit: i64) -> AloneToday {
        let request = AloneRequest {
            staff: action.staff,
            amount: action.amount,
            service: action.service,
            action: action.action,
            subject: action.subject,
            limit,
        };
        match self
            .client
            .post::<_, AloneAnswer>(&self.base, ALONE_ROUTE, &[], &request)
            .await
        {
            Ok(reply) => match reply.body {
                Some(answer) if reply.status.is_success() => {
                    if answer.recorded {
                        AloneToday::Total(answer.total_before)
                    } else {
                        AloneToday::Total(answer.total_before.max(limit.saturating_add(1)))
                    }
                }
                _ => {
                    warn!(
                        status = reply.status.as_u16(),
                        "money-service did not record an action of staff taken alone, so it waits for approval"
                    );
                    AloneToday::Unknown
                }
            },
            Err(unanswered) => {
                warn!(error = %unanswered, "money-service did not answer the book of actions taken alone, so the action waits for approval");
                AloneToday::Unknown
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decided(decision: &str, staff: &str) -> Decision {
        Decision {
            decision: decision.to_owned(),
            staff: Some(staff.to_owned()),
            reason_code: None,
            reason: None,
            reference: None,
            decided_at: String::new(),
        }
    }

    fn approved(reason: &str) -> ApprovalRequest {
        ApprovalRequest {
            id: 42,
            action: "CLOSE_AS_NOT_PAID".to_owned(),
            subject: "remittance:review:x".to_owned(),
            amount: 2_000_000,
            needed: Needed::SecondPersonAndAdmin,
            why: Why::Amount,
            requested_by: "kim".to_owned(),
            reason_code: "CONFIRMED_WITH_THE_OTHER_SIDE".to_owned(),
            reason: reason.to_owned(),
            reference: "BANK-CASE-7".to_owned(),
            detail: Value::Null,
            status: ApprovalStatus::Approved,
            outcome: None,
            requested_at: OffsetDateTime::UNIX_EPOCH,
            decisions: vec![
                decided("REQUESTED", "kim"),
                decided("APPROVED", "lee"),
                decided("APPROVED_AS_ADMIN", "park"),
            ],
        }
    }

    #[test]
    fn an_approved_action_is_carried_out_in_the_name_of_the_requester_and_names_the_approval_and_its_approvers()
     {
        let carried = approved("The bank cannot find the transfer").carried_by();

        assert_eq!(carried.staff, "kim");
        assert_eq!(carried.code, "CONFIRMED_WITH_THE_OTHER_SIDE");
        assert_eq!(carried.reference.as_deref(), Some("BANK-CASE-7"));
        assert_eq!(
            carried.note,
            "The bank cannot find the transfer (approval 42 by lee, park)"
        );
    }

    #[test]
    fn the_reason_of_an_approved_action_stays_within_the_longest_reason() {
        let carried = approved(&"a".repeat(crate::staff::LONGEST_REASON)).carried_by();

        assert_eq!(carried.note.chars().count(), crate::staff::LONGEST_REASON);
        assert!(carried.note.ends_with("(approval 42 by lee, park)"));
    }
}
