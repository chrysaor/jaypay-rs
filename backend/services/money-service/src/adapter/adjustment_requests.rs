use jaypay_business_zone::BusinessZone;
use jaypay_common::{
    approval::{AloneToday, Needed, Tiers, Why},
    approval_book::{
        AloneAction, ApprovalRequest, ApprovalStatus, CarriedOut, NewApproval, Opened,
        carried_out_in, open_in,
    },
    staff::StaffReason,
};
use std::{
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

use prometheus_client::{
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{MetricType, counter::ConstCounter},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use tracing::{error, info};
use uuid::Uuid;

use crate::adapter::{
    approvals::{
        Adjusted, Adjustment, LEDGER_ADJUSTMENT, SERVICE, adjust_requested, alone_day_in,
        alone_key, counted_alone_in, takes_held_money,
    },
    payout_control,
};

pub const DIGEST_VERSION: i16 = 1;
const ADJUSTED: &str = "ADJUSTED";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestPath {
    Alone,
    Approval,
}

impl RequestPath {
    pub fn name(self) -> &'static str {
        match self {
            Self::Alone => "ALONE",
            Self::Approval => "APPROVAL",
        }
    }

    fn named(name: &str) -> Option<Self> {
        [Self::Alone, Self::Approval]
            .into_iter()
            .find(|path| path.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestLink {
    pub request_id: Uuid,
    pub path: RequestPath,
    pub approval_id: Option<i64>,
}

impl RequestLink {
    pub fn entry_key(&self) -> String {
        entry_key_of(self.request_id)
    }
}

pub fn entry_key_of(request_id: Uuid) -> String {
    format!("adjustment:req:{request_id}")
}

pub fn subject_of(request_id: Uuid) -> String {
    format!("money:adjustment:req:{request_id}")
}

pub struct AdjustmentAsked {
    pub request_id: Uuid,
    pub adjustment: Adjustment,
    pub by: StaffReason,
}

impl AdjustmentAsked {
    pub fn subject(&self) -> String {
        subject_of(self.request_id)
    }

    pub fn digest(&self) -> String {
        let mut digest = Sha256::new();
        let mut field = |value: &str| {
            digest.update((value.len() as u64).to_be_bytes());
            digest.update(value.as_bytes());
        };
        field(self.by.staff.trim());
        field(self.by.code);
        field(&self.by.note);
        match &self.by.reference {
            Some(reference) => {
                field("1");
                field(reference);
            }
            None => field("0"),
        }
        field(&self.adjustment.incident);
        field(&self.adjustment.lines.len().to_string());
        for line in &self.adjustment.lines {
            field(&line.account_type);
            field(line.account_owner.trim());
            field(&line.amount.to_string());
        }
        digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn approval(&self, needed: Needed, why: Why) -> NewApproval {
        let mut detail = self.adjustment.detail();
        detail["requestId"] = json!(self.request_id.to_string());
        NewApproval {
            action: LEDGER_ADJUSTMENT,
            subject: self.subject(),
            amount: self.adjustment.amount,
            needed,
            why,
            reason: self.by.clone(),
            detail,
        }
    }

    fn expected(&self) -> Expected {
        Expected {
            subject: self.subject(),
            amount: self.adjustment.amount,
            incident: self.adjustment.incident.clone(),
            staff: self.by.staff.clone(),
        }
    }

    fn adjusted(&self, recorded: Recorded) -> Adjusted {
        Adjusted {
            adjustment_id: recorded.adjustment_id,
            entry_key: recorded.entry_key,
            amount: recorded.amount,
            incident: recorded.incident,
            proposed_by: recorded.proposed_by,
            approval_id: recorded.approval_id,
            lines: self.adjustment.lines.clone(),
            request_id: Some(self.request_id.to_string()),
        }
    }
}

#[derive(Debug)]
pub enum Answer {
    Recorded(Adjusted),
    Opened(Box<ApprovalRequest>),
    StillWaiting(i64),
    Ended,
    UsedForAnother,
    Restricted,
    Held,
    Inconsistent(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recorded {
    pub adjustment_id: i64,
    pub entry_key: String,
    pub amount: i64,
    pub incident: String,
    pub proposed_by: String,
    pub approval_id: Option<i64>,
    pub request_id: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalFound {
    pub id: i64,
    pub status: ApprovalStatus,
    pub action: String,
    pub subject: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: RequestPath,
    pub digest_version: i16,
    pub digest: String,
    pub approval: Option<ApprovalFound>,
    pub by_request: Option<Recorded>,
    pub by_approval: Option<Recorded>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expected {
    pub subject: String,
    pub amount: i64,
    pub incident: String,
    pub staff: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Replay {
    Recorded(Recorded),
    Waiting(i64),
    Ended,
    Inconsistent(&'static str),
}

pub fn replay(found: &Found, expected: &Expected) -> Replay {
    match found.path {
        RequestPath::Alone => match (&found.approval, &found.by_request) {
            (None, Some(recorded)) if recorded.approval_id.is_none() => {
                Replay::Recorded(recorded.clone())
            }
            (None, None) => Replay::Inconsistent("ALONE_WITHOUT_AN_ADJUSTMENT"),
            _ => Replay::Inconsistent("ALONE_WITH_AN_APPROVAL"),
        },
        RequestPath::Approval => {
            let Some(approval) = &found.approval else {
                return Replay::Inconsistent("APPROVAL_MISSING");
            };
            let recorded = match posting(found, approval, expected) {
                Ok(recorded) => recorded,
                Err(why) => return Replay::Inconsistent(why),
            };
            match (approval.status, recorded) {
                (ApprovalStatus::Waiting | ApprovalStatus::Approved, None) => {
                    Replay::Waiting(approval.id)
                }
                (ApprovalStatus::Approved | ApprovalStatus::CarriedOut, Some(recorded)) => {
                    Replay::Recorded(recorded)
                }
                (
                    ApprovalStatus::Refused
                    | ApprovalStatus::Cancelled
                    | ApprovalStatus::Expired
                    | ApprovalStatus::Overtaken,
                    None,
                ) => Replay::Ended,
                (ApprovalStatus::CarriedOut, None) => {
                    Replay::Inconsistent("CARRIED_OUT_WITHOUT_AN_ADJUSTMENT")
                }
                (_, Some(_)) => Replay::Inconsistent("ADJUSTMENT_OF_AN_APPROVAL_NOT_APPROVED"),
            }
        }
    }
}

fn posting(
    found: &Found,
    approval: &ApprovalFound,
    expected: &Expected,
) -> Result<Option<Recorded>, &'static str> {
    match (&found.by_request, &found.by_approval) {
        (None, None) => Ok(None),
        (Some(mine), Some(theirs)) if mine.adjustment_id == theirs.adjustment_id => {
            Ok(Some(mine.clone()))
        }
        (Some(_), _) => Err("ADJUSTMENT_OF_ANOTHER_APPROVAL"),
        (None, Some(theirs)) if theirs.request_id.is_some() => Err("ADJUSTMENT_OF_ANOTHER_REQUEST"),
        (None, Some(theirs)) if carried_by_the_release_before(theirs, approval, expected) => {
            Ok(Some(theirs.clone()))
        }
        (None, Some(_)) => Err("ADJUSTMENT_NOT_OF_THIS_REQUEST"),
    }
}

fn carried_by_the_release_before(
    recorded: &Recorded,
    approval: &ApprovalFound,
    expected: &Expected,
) -> bool {
    approval.action == LEDGER_ADJUSTMENT
        && approval.subject == expected.subject
        && recorded.amount == expected.amount
        && recorded.incident == expected.incident
        && recorded.proposed_by == expected.staff
}

macro_rules! found_of {
    () => {
        "SELECT request.request_id, request.path, request.digest_version, request.body_digest, \
                request.staff, request.amount, approval.detail ->> 'incident' AS approval_incident, \
                approval.approval_id, approval.status, approval.action, approval.subject, \
                mine.adjustment_id AS mine_id, mine.entry_key AS mine_key, mine.amount AS mine_amount, \
                mine.incident AS mine_incident, mine.proposed_by AS mine_by, \
                mine.approval_id AS mine_approval, mine.request_id AS mine_request, \
                theirs.adjustment_id AS theirs_id, theirs.entry_key AS theirs_key, theirs.amount AS theirs_amount, \
                theirs.incident AS theirs_incident, theirs.proposed_by AS theirs_by, \
                theirs.approval_id AS theirs_approval, theirs.request_id AS theirs_request \
         FROM ledger_adjustment_request request \
         LEFT JOIN approval_request approval ON approval.approval_id = request.approval_id \
         LEFT JOIN ledger_adjustment mine ON mine.request_id = request.request_id \
         LEFT JOIN ledger_adjustment theirs ON theirs.approval_id = request.approval_id"
    };
}

fn recorded_of(row: &PgRow, side: &str) -> Result<Option<Recorded>, sqlx::Error> {
    let column = |name: &str| format!("{side}_{name}");
    let Some(adjustment_id) = row.try_get::<Option<i64>, _>(column("id").as_str())? else {
        return Ok(None);
    };
    Ok(Some(Recorded {
        adjustment_id,
        entry_key: row.try_get(column("key").as_str())?,
        amount: row.try_get(column("amount").as_str())?,
        incident: row.try_get(column("incident").as_str())?,
        proposed_by: row.try_get(column("by").as_str())?,
        approval_id: row.try_get(column("approval").as_str())?,
        request_id: row.try_get(column("request").as_str())?,
    }))
}

fn found_from(row: &PgRow) -> Result<Found, sqlx::Error> {
    let unreadable = |what: &str| sqlx::Error::Protocol(format!("an adjustment request {what}"));
    let path: String = row.try_get("path")?;
    let approval = match row.try_get::<Option<i64>, _>("approval_id")? {
        Some(id) => {
            let status: String = row.try_get("status")?;
            Some(ApprovalFound {
                id,
                status: ApprovalStatus::parse(&status)
                    .ok_or_else(|| unreadable("has an approval of an unknown status"))?,
                action: row.try_get("action")?,
                subject: row.try_get("subject")?,
            })
        }
        None => None,
    };
    Ok(Found {
        path: RequestPath::named(&path).ok_or_else(|| unreadable("has an unknown path"))?,
        digest_version: row.try_get("digest_version")?,
        digest: row.try_get("body_digest")?,
        approval,
        by_request: recorded_of(row, "mine")?,
        by_approval: recorded_of(row, "theirs")?,
    })
}

async fn found_in(
    connection: &mut PgConnection,
    request_id: Uuid,
) -> Result<Option<Found>, sqlx::Error> {
    let row = sqlx::query(concat!(found_of!(), " WHERE request.request_id = $1"))
        .bind(request_id)
        .fetch_optional(&mut *connection)
        .await?;
    row.as_ref().map(found_from).transpose()
}

async fn locked(connection: &mut PgConnection, request_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("adjustment-request:{request_id}"))
        .execute(&mut *connection)
        .await?;
    Ok(())
}

async fn inserted(
    connection: &mut PgConnection,
    asked: &AdjustmentAsked,
    path: RequestPath,
    approval_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO ledger_adjustment_request (request_id, path, approval_id, digest_version, body_digest, staff, amount) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(asked.request_id)
    .bind(path.name())
    .bind(approval_id)
    .bind(DIGEST_VERSION)
    .bind(asked.digest())
    .bind(asked.by.staff.trim())
    .bind(asked.adjustment.amount)
    .execute(&mut *connection)
    .await?;
    Ok(())
}

async fn key_taken(connection: &mut PgConnection, key: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM ledger_entry WHERE entry_key = $1) \
             OR EXISTS (SELECT 1 FROM ledger_command WHERE business_id = $1)",
    )
    .bind(key)
    .fetch_one(&mut *connection)
    .await
}

fn answer_of(found: &Found, asked: &AdjustmentAsked) -> Answer {
    if found.digest_version != DIGEST_VERSION {
        return Answer::Inconsistent("DIGEST_VERSION_UNKNOWN");
    }
    if found.digest != asked.digest() {
        return Answer::UsedForAnother;
    }
    match replay(found, &asked.expected()) {
        Replay::Recorded(recorded) => Answer::Recorded(asked.adjusted(recorded)),
        Replay::Waiting(approval_id) => Answer::StillWaiting(approval_id),
        Replay::Ended => Answer::Ended,
        Replay::Inconsistent(why) => Answer::Inconsistent(why),
    }
}

pub async fn ask(
    pool: &PgPool,
    tiers: Tiers,
    zone: &BusinessZone,
    asked: &AdjustmentAsked,
) -> Result<Answer, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    locked(&mut transaction, asked.request_id).await?;
    if let Some(found) = found_in(&mut transaction, asked.request_id).await? {
        return Ok(noted(asked, answer_of(&found, asked)));
    }
    if asked.adjustment.restricted() {
        return Ok(Answer::Restricted);
    }
    let amount = asked.adjustment.amount;
    if tiers.by_amount(amount) != Needed::Alone {
        let (needed, why) = tiers.needed(amount, AloneToday::Total(0));
        return waiting(transaction, asked, needed, why).await;
    }
    let subject = asked.subject();
    let action = AloneAction {
        staff: &asked.by.staff,
        amount,
        service: SERVICE,
        action: LEDGER_ADJUSTMENT,
        subject: &subject,
    };
    let key = alone_key(&action);
    let day = alone_day_in(&mut transaction, asked.by.staff.trim(), &key, zone).await?;
    if !tiers.may_act_alone(day.total_before) {
        let (needed, why) = tiers.needed(amount, AloneToday::Total(day.total_before));
        return waiting(transaction, asked, needed, why).await;
    }
    payout_control::held_for_a_correction(&mut transaction).await?;
    if takes_held_money(&mut transaction, &asked.adjustment).await? {
        return Ok(Answer::Held);
    }
    let link = RequestLink {
        request_id: asked.request_id,
        path: RequestPath::Alone,
        approval_id: None,
    };
    if key_taken(&mut transaction, &link.entry_key()).await? {
        return Ok(noted(asked, Answer::Inconsistent("ENTRY_KEY_TAKEN")));
    }
    let control_revision = payout_control::advanced_by_a_correction(&mut transaction).await?;
    inserted(&mut transaction, asked, RequestPath::Alone, None).await?;
    if !counted_alone_in(&mut transaction, &key, &day.day, &action).await? {
        return Ok(noted(asked, Answer::Inconsistent("ALONE_ACTION_KEY_TAKEN")));
    }
    let adjusted = adjust_requested(
        &mut transaction,
        &asked.adjustment,
        &asked.by,
        link,
        control_revision,
    )
    .await?;
    transaction.commit().await?;
    Ok(Answer::Recorded(adjusted))
}

async fn waiting(
    mut transaction: sqlx::Transaction<'_, sqlx::Postgres>,
    asked: &AdjustmentAsked,
    needed: Needed,
    why: Why,
) -> Result<Answer, sqlx::Error> {
    let Opened::Waiting(request) = open_in(&mut transaction, &asked.approval(needed, why)).await?
    else {
        return Ok(noted(asked, Answer::Inconsistent("APPROVAL_SUBJECT_TAKEN")));
    };
    inserted(
        &mut transaction,
        asked,
        RequestPath::Approval,
        Some(request.id),
    )
    .await?;
    transaction.commit().await?;
    info!(
        approval_id = request.id,
        request_id = %asked.request_id,
        amount = request.amount,
        needed = request.needed.as_str(),
        why = request.why.as_str(),
        staff = request.requested_by,
        "An adjustment request waits for approval"
    );
    Ok(Answer::Opened(request))
}

fn noted(asked: &AdjustmentAsked, answer: Answer) -> Answer {
    if let Answer::Inconsistent(why) = &answer {
        REFUSED_AS_INCONSISTENT.fetch_add(1, Ordering::Relaxed);
        error!(
            request_id = %asked.request_id,
            why,
            "The facts of an adjustment request do not agree, so nothing was posted"
        );
    }
    answer
}

pub async fn of_the_approval(pool: &PgPool, approval_id: i64) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT request_id FROM ledger_adjustment_request WHERE approval_id = $1")
        .bind(approval_id)
        .fetch_optional(pool)
        .await
}

pub async fn carry_out(
    pool: &PgPool,
    request: &ApprovalRequest,
    request_id: Uuid,
    adjustment: &Adjustment,
) -> CarriedOut {
    match carried(pool, request, request_id, adjustment).await {
        Ok(carried) => carried,
        Err(error) => CarriedOut::NotYet(error.to_string()),
    }
}

async fn carried(
    pool: &PgPool,
    request: &ApprovalRequest,
    request_id: Uuid,
    adjustment: &Adjustment,
) -> Result<CarriedOut, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    locked(&mut transaction, request_id).await?;
    let Some(found) = found_in(&mut transaction, request_id).await? else {
        return Ok(CarriedOut::NotYet(
            "the adjustment request of the approval is not found".to_owned(),
        ));
    };
    let expected = Expected {
        subject: subject_of(request_id),
        amount: adjustment.amount,
        incident: adjustment.incident.clone(),
        staff: request.requested_by.clone(),
    };
    match replay(&found, &expected) {
        Replay::Recorded(_) => {
            carried_out_in(&mut transaction, request.id, ADJUSTED).await?;
            transaction.commit().await?;
            Ok(CarriedOut::Done(ADJUSTED.to_owned()))
        }
        Replay::Waiting(_)
            if found.approval.as_ref().map(|approval| approval.status)
                == Some(ApprovalStatus::Approved) =>
        {
            post_approved(transaction, request, request_id, adjustment).await
        }
        Replay::Waiting(_) => Ok(CarriedOut::NotYet(
            "the approval of the adjustment request is not approved".to_owned(),
        )),
        Replay::Ended => Ok(CarriedOut::Overtaken("ADJUSTMENT_REQUEST_ENDED".to_owned())),
        Replay::Inconsistent(why) => {
            REFUSED_AS_INCONSISTENT.fetch_add(1, Ordering::Relaxed);
            error!(
                %request_id,
                approval_id = request.id,
                why,
                "The facts of an adjustment request do not agree, so its approval is not carried out"
            );
            Ok(CarriedOut::NotYet(format!(
                "ADJUSTMENT_REQUEST_INCONSISTENT: {why}"
            )))
        }
    }
}

async fn post_approved(
    mut transaction: sqlx::Transaction<'_, sqlx::Postgres>,
    request: &ApprovalRequest,
    request_id: Uuid,
    adjustment: &Adjustment,
) -> Result<CarriedOut, sqlx::Error> {
    if adjustment.restricted() {
        return Ok(CarriedOut::Overtaken("ADJUSTMENT_RESTRICTED".to_owned()));
    }
    payout_control::held_for_a_correction(&mut transaction).await?;
    if takes_held_money(&mut transaction, adjustment).await? {
        return Ok(CarriedOut::NotYet(
            "MERCHANT_MONEY_HELD: the adjustment takes what an open hold set aside of what a merchant is owed"
                .to_owned(),
        ));
    }
    let link = RequestLink {
        request_id,
        path: RequestPath::Approval,
        approval_id: Some(request.id),
    };
    if key_taken(&mut transaction, &link.entry_key()).await? {
        REFUSED_AS_INCONSISTENT.fetch_add(1, Ordering::Relaxed);
        error!(%request_id, approval_id = request.id, "The key of an approved adjustment request is taken, so it is not carried out");
        return Ok(CarriedOut::NotYet(
            "ADJUSTMENT_REQUEST_INCONSISTENT: ENTRY_KEY_TAKEN".to_owned(),
        ));
    }
    let control_revision = payout_control::advanced_by_a_correction(&mut transaction).await?;
    adjust_requested(
        &mut transaction,
        adjustment,
        &request.requester(),
        link,
        control_revision,
    )
    .await?;
    if !carried_out_in(&mut transaction, request.id, ADJUSTED).await? {
        return Ok(CarriedOut::NotYet(
            "the approval of the adjustment request was ended by another".to_owned(),
        ));
    }
    transaction.commit().await?;
    Ok(CarriedOut::Done(ADJUSTED.to_owned()))
}

static REFUSED_AS_INCONSISTENT: AtomicU64 = AtomicU64::new(0);

pub fn encode_refused(encoder: &mut DescriptorEncoder) -> Result<(), fmt::Error> {
    ConstCounter::new(REFUSED_AS_INCONSISTENT.load(Ordering::Relaxed)).encode(
        encoder.encode_descriptor(
            "jaypay_adjustment_requests_refused_as_inconsistent",
            "Copies of adjustment requests and carries of their approvals this instance refused because what the ledger keeps of the request does not agree",
            None,
            MetricType::Counter,
        )?,
    )
}

const COUNTED_AT_ONCE: i64 = 500;

pub async fn inconsistent(pool: &PgPool) -> Result<i64, sqlx::Error> {
    let mut counted = 0;
    let mut after = Uuid::nil();
    loop {
        let rows = sqlx::query(concat!(
            found_of!(),
            " WHERE request.request_id > $1 ORDER BY request.request_id LIMIT $2"
        ))
        .bind(after)
        .bind(COUNTED_AT_ONCE)
        .fetch_all(pool)
        .await?;
        for row in &rows {
            after = row.try_get("request_id")?;
            if !agrees(row, after) {
                counted += 1;
            }
        }
        if (rows.len() as i64) < COUNTED_AT_ONCE {
            return Ok(counted);
        }
    }
}

fn agrees(row: &PgRow, request_id: Uuid) -> bool {
    let expected = || -> Result<Expected, sqlx::Error> {
        Ok(Expected {
            subject: subject_of(request_id),
            amount: row.try_get("amount")?,
            incident: row
                .try_get::<Option<String>, _>("approval_incident")?
                .unwrap_or_default(),
            staff: row.try_get("staff")?,
        })
    };
    match (found_from(row), expected()) {
        (Ok(found), Ok(expected)) => !matches!(replay(&found, &expected), Replay::Inconsistent(_)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded(id: i64, approval_id: Option<i64>, request_id: Option<Uuid>) -> Recorded {
        Recorded {
            adjustment_id: id,
            entry_key: format!("adjustment:req:{id}"),
            amount: 500,
            incident: "INC-7".to_owned(),
            proposed_by: "operator-kim".to_owned(),
            approval_id,
            request_id,
        }
    }

    fn expected(request_id: Uuid) -> Expected {
        Expected {
            subject: subject_of(request_id),
            amount: 500,
            incident: "INC-7".to_owned(),
            staff: "operator-kim".to_owned(),
        }
    }

    fn approval(status: ApprovalStatus, request_id: Uuid) -> ApprovalFound {
        ApprovalFound {
            id: 9,
            status,
            action: LEDGER_ADJUSTMENT.to_owned(),
            subject: subject_of(request_id),
        }
    }

    fn found(path: RequestPath, approval: Option<ApprovalFound>) -> Found {
        Found {
            path,
            digest_version: DIGEST_VERSION,
            digest: String::new(),
            approval,
            by_request: None,
            by_approval: None,
        }
    }

    #[test]
    fn a_request_recorded_alone_answers_its_adjustment_and_nothing_else() {
        let id = Uuid::now_v7();
        let mut alone = found(RequestPath::Alone, None);
        assert_eq!(
            replay(&alone, &expected(id)),
            Replay::Inconsistent("ALONE_WITHOUT_AN_ADJUSTMENT")
        );
        alone.by_request = Some(recorded(1, None, Some(id)));
        assert_eq!(
            replay(&alone, &expected(id)),
            Replay::Recorded(recorded(1, None, Some(id)))
        );
        alone.approval = Some(approval(ApprovalStatus::Waiting, id));
        assert_eq!(
            replay(&alone, &expected(id)),
            Replay::Inconsistent("ALONE_WITH_AN_APPROVAL")
        );
    }

    #[test]
    fn a_request_that_waits_for_approval_is_answered_by_the_status_of_its_approval() {
        let id = Uuid::now_v7();
        for (status, answer) in [
            (ApprovalStatus::Waiting, Replay::Waiting(9)),
            (ApprovalStatus::Approved, Replay::Waiting(9)),
            (
                ApprovalStatus::CarriedOut,
                Replay::Inconsistent("CARRIED_OUT_WITHOUT_AN_ADJUSTMENT"),
            ),
            (ApprovalStatus::Refused, Replay::Ended),
            (ApprovalStatus::Cancelled, Replay::Ended),
            (ApprovalStatus::Expired, Replay::Ended),
            (ApprovalStatus::Overtaken, Replay::Ended),
        ] {
            let waiting = found(RequestPath::Approval, Some(approval(status, id)));
            assert_eq!(replay(&waiting, &expected(id)), answer, "{status:?}");
        }
    }

    #[test]
    fn an_approved_request_answers_its_adjustment_only_while_the_approval_allows_one() {
        let id = Uuid::now_v7();
        for (status, answer) in [
            (
                ApprovalStatus::CarriedOut,
                Replay::Recorded(recorded(1, Some(9), Some(id))),
            ),
            (
                ApprovalStatus::Approved,
                Replay::Recorded(recorded(1, Some(9), Some(id))),
            ),
            (
                ApprovalStatus::Waiting,
                Replay::Inconsistent("ADJUSTMENT_OF_AN_APPROVAL_NOT_APPROVED"),
            ),
            (
                ApprovalStatus::Refused,
                Replay::Inconsistent("ADJUSTMENT_OF_AN_APPROVAL_NOT_APPROVED"),
            ),
        ] {
            let mut carried = found(RequestPath::Approval, Some(approval(status, id)));
            carried.by_request = Some(recorded(1, Some(9), Some(id)));
            carried.by_approval = Some(recorded(1, Some(9), Some(id)));
            assert_eq!(replay(&carried, &expected(id)), answer, "{status:?}");
        }
    }

    #[test]
    fn an_adjustment_a_carrier_of_the_release_before_wrote_is_recognised_only_when_it_is_of_this_request()
     {
        let id = Uuid::now_v7();
        let mut carried = found(
            RequestPath::Approval,
            Some(approval(ApprovalStatus::CarriedOut, id)),
        );
        carried.by_approval = Some(recorded(1, Some(9), None));
        assert_eq!(
            replay(&carried, &expected(id)),
            Replay::Recorded(recorded(1, Some(9), None))
        );
        let mut other_amount = expected(id);
        other_amount.amount = 501;
        assert_eq!(
            replay(&carried, &other_amount),
            Replay::Inconsistent("ADJUSTMENT_NOT_OF_THIS_REQUEST")
        );
        let mut other_subject = carried.clone();
        other_subject.approval = Some(ApprovalFound {
            subject: subject_of(Uuid::now_v7()),
            ..approval(ApprovalStatus::CarriedOut, id)
        });
        assert_eq!(
            replay(&other_subject, &expected(id)),
            Replay::Inconsistent("ADJUSTMENT_NOT_OF_THIS_REQUEST")
        );
    }

    #[test]
    fn adjustments_that_point_at_another_request_or_another_approval_are_never_answered() {
        let id = Uuid::now_v7();
        let mut crossed = found(
            RequestPath::Approval,
            Some(approval(ApprovalStatus::CarriedOut, id)),
        );
        crossed.by_approval = Some(recorded(1, Some(9), Some(Uuid::now_v7())));
        assert_eq!(
            replay(&crossed, &expected(id)),
            Replay::Inconsistent("ADJUSTMENT_OF_ANOTHER_REQUEST")
        );
        let mut two = found(
            RequestPath::Approval,
            Some(approval(ApprovalStatus::CarriedOut, id)),
        );
        two.by_request = Some(recorded(1, Some(9), Some(id)));
        two.by_approval = Some(recorded(2, Some(9), None));
        assert_eq!(
            replay(&two, &expected(id)),
            Replay::Inconsistent("ADJUSTMENT_OF_ANOTHER_APPROVAL")
        );
        assert_eq!(
            replay(&found(RequestPath::Approval, None), &expected(id)),
            Replay::Inconsistent("APPROVAL_MISSING")
        );
    }

    #[test]
    fn the_digest_reads_every_field_and_the_order_of_the_lines_and_not_the_spaces_around_an_owner()
    {
        let asked = |owner: &str, first: i64| AdjustmentAsked {
            request_id: Uuid::nil(),
            adjustment: Adjustment {
                lines: vec![
                    crate::adapter::approvals::AdjustmentLine {
                        account_type: "ADJUSTMENTS".to_owned(),
                        account_owner: String::new(),
                        amount: first,
                    },
                    crate::adapter::approvals::AdjustmentLine {
                        account_type: "WALLET".to_owned(),
                        account_owner: owner.to_owned(),
                        amount: -first,
                    },
                ],
                incident: "INC-7".to_owned(),
                amount: first.abs(),
            },
            by: StaffReason {
                code: "SYSTEM_FAULT",
                note: "note".to_owned(),
                reference: Some("ticket 7".to_owned()),
                staff: "operator-kim".to_owned(),
            },
        };
        assert_eq!(asked("m-1", 5).digest(), asked(" m-1 ", 5).digest());
        assert_ne!(asked("m-1", 5).digest(), asked("m-1", -5).digest());
        let mut without_reference = asked("m-1", 5);
        without_reference.by.reference = None;
        assert_ne!(asked("m-1", 5).digest(), without_reference.digest());
        let mut another_staff = asked("m-1", 5);
        another_staff.by.staff = "operator-lee".to_owned();
        assert_ne!(asked("m-1", 5).digest(), another_staff.digest());
    }
}
