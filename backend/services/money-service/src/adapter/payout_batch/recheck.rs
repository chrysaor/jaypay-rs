use jaypay_common::{
    database::Database,
    jobs::Asked,
    paging::{Listed, Page},
};
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{begin, lock_merchant, stop_waiting};
use crate::domain::payout_batch::{BatchWork, Checked, RecheckOutcome};

macro_rules! recheck {
    () => {
        "recheck_id, batch_id, kind, request_key, staff, reason_code, reason, reference, asked_at, stopped_at, \
         stopped_because, stopped_at_payment, payments, amount"
    };
}

const HOLD_THE_BATCH: &str =
    "SELECT merchant_id FROM payout_batch_draft WHERE batch_id = $1 FOR NO KEY UPDATE";

const SAID_BEFORE: &str = concat!(
    "SELECT ",
    recheck!(),
    " FROM payout_batch_recheck WHERE batch_id = $1 AND request_key = $2"
);

const STOPPED: &str = "SELECT 'DRAFT' AS kind, stopped_at, stopped_because, stopped_at_payment, payments, amount \
     FROM payout_batch_draft WHERE batch_id = $1 AND stopped_at IS NOT NULL \
     UNION ALL SELECT kind, stopped_at, stopped_because, stopped_at_payment, payments, amount \
     FROM payout_batch_work WHERE batch_id = $1 AND stopped_at IS NOT NULL";

const RECORD: &str = concat!(
    "INSERT INTO payout_batch_recheck (batch_id, kind, request_key, staff, reason_code, reason, reference, \
         asked_at, stopped_at, stopped_because, stopped_at_payment, payments, amount) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, clock_timestamp(), $8, $9, $10, $11, $12) RETURNING ",
    recheck!()
);

const DRAFT_FROM_THE_START: &str = "UPDATE payout_batch_draft SET passed_order = 0, payments = 0, amount = 0, \
         served_at = clock_timestamp(), stopped_at = NULL, stopped_because = NULL, stopped_at_payment = NULL \
     WHERE batch_id = $1";

const WORK_FROM_THE_START: &str = "UPDATE payout_batch_work SET through_payment_id = 0, payments = 0, amount = 0, \
         served_at = clock_timestamp(), stopped_at = NULL, stopped_because = NULL, stopped_at_payment = NULL \
     WHERE batch_id = $1 AND kind = $2";

const KEPT: &str = "SELECT again.*, \
       EXISTS (SELECT 1 FROM payout_batch_recheck later WHERE later.batch_id = again.batch_id \
         AND later.kind = again.kind AND later.recheck_id > again.recheck_id) AS asked_again, \
       CASE WHEN again.kind = 'DRAFT' THEN draft.stopped_at ELSE work.stopped_at END IS NOT NULL AS stopped_now, \
       again.kind = 'DRAFT' AND draft.dropped_at IS NOT NULL AS dropped, \
       CASE WHEN again.kind = 'DRAFT' THEN draft.sealed_at ELSE work.done_at END IS NOT NULL AS done, \
       hold.recorded_at AS held_since, hold.ended_at AS hold_ended_at \
     FROM payout_batch_recheck again JOIN payout_batch_draft draft USING (batch_id) \
     LEFT JOIN payout_batch_work work ON work.batch_id = again.batch_id AND work.kind = again.kind \
     LEFT JOIN payout_batch_evidence hold ON hold.ended_by_recheck = again.recheck_id \
     WHERE again.batch_id = $1 AND ($2::bigint IS NULL OR again.recheck_id < $2) \
     ORDER BY again.recheck_id DESC LIMIT $3";

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Recheck {
    pub recheck_id: i64,
    pub batch_id: Uuid,
    pub kind: String,
    pub request_key: String,
    pub staff: String,
    pub reason_code: String,
    pub reason: String,
    pub reference: Option<String>,
    pub asked_at: OffsetDateTime,
    pub stopped_at: OffsetDateTime,
    pub stopped_because: String,
    pub stopped_at_payment: Option<i64>,
    pub payments: i64,
    pub amount: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct RecheckKept {
    #[sqlx(flatten)]
    pub recheck: Recheck,
    asked_again: bool,
    stopped_now: bool,
    dropped: bool,
    done: bool,
    pub held_since: Option<OffsetDateTime>,
    pub hold_ended_at: Option<OffsetDateTime>,
}

impl RecheckKept {
    pub fn outcome(&self) -> RecheckOutcome {
        RecheckOutcome::of(self.asked_again, self.stopped_now, self.dropped, self.done)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotRechecked {
    Unknown,
    NotStopped,
    KeyOfAnotherRequest,
}

#[derive(FromRow)]
struct Stopped {
    kind: String,
    stopped_at: OffsetDateTime,
    stopped_because: String,
    stopped_at_payment: Option<i64>,
    payments: i64,
    amount: i64,
}

impl Stopped {
    fn checked(&self) -> Result<Checked, sqlx::Error> {
        if self.kind == Checked::Draft.name() {
            return Ok(Checked::Draft);
        }
        BatchWork::named(&self.kind)
            .map(Checked::Work)
            .ok_or_else(|| sqlx::Error::Protocol("A payout batch has unknown work".into()))
    }
}

pub async fn recheck(
    database: &Database,
    batch_id: Uuid,
    asked: Asked<'_>,
) -> Result<Result<Recheck, NotRechecked>, sqlx::Error> {
    let mut tx = begin(database).await?;
    let merchant_id: Option<i64> = sqlx::query_scalar(HOLD_THE_BATCH)
        .bind(batch_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(merchant_id) = merchant_id else {
        return Ok(Err(NotRechecked::Unknown));
    };
    if let Some(said) = said_before(&mut tx, batch_id, asked).await? {
        return Ok(said);
    }
    let stopped: Option<Stopped> = sqlx::query_as(STOPPED)
        .bind(batch_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(stopped) = stopped else {
        return Ok(Err(NotRechecked::NotStopped));
    };
    let checked = stopped.checked()?;
    let recheck = record(&mut tx, batch_id, asked, checked, &stopped).await?;
    match checked {
        Checked::Draft => {
            lock_merchant(&mut tx, merchant_id).await?;
            sqlx::query(DRAFT_FROM_THE_START)
                .bind(batch_id)
                .execute(&mut *tx)
                .await?;
            stop_waiting(&mut tx, merchant_id).await?;
        }
        Checked::Work(work) => {
            sqlx::query(WORK_FROM_THE_START)
                .bind(batch_id)
                .bind(work.name())
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(Ok(recheck))
}

async fn said_before(
    tx: &mut PgConnection,
    batch_id: Uuid,
    asked: Asked<'_>,
) -> Result<Option<Result<Recheck, NotRechecked>>, sqlx::Error> {
    let before: Option<Recheck> = sqlx::query_as(SAID_BEFORE)
        .bind(batch_id)
        .bind(asked.request_key)
        .fetch_optional(tx)
        .await?;
    let reason = asked.reason;
    Ok(before.map(|before| {
        let the_same = before.staff == reason.staff
            && before.reason_code == reason.code
            && before.reason == reason.note
            && before.reference == reason.reference;
        the_same
            .then_some(before)
            .ok_or(NotRechecked::KeyOfAnotherRequest)
    }))
}

async fn record(
    tx: &mut PgConnection,
    batch_id: Uuid,
    asked: Asked<'_>,
    checked: Checked,
    stopped: &Stopped,
) -> Result<Recheck, sqlx::Error> {
    sqlx::query_as(RECORD)
        .bind(batch_id)
        .bind(checked.name())
        .bind(asked.request_key)
        .bind(&asked.reason.staff)
        .bind(asked.reason.code)
        .bind(&asked.reason.note)
        .bind(&asked.reason.reference)
        .bind(stopped.stopped_at)
        .bind(&stopped.stopped_because)
        .bind(stopped.stopped_at_payment)
        .bind(stopped.payments)
        .bind(stopped.amount)
        .fetch_one(tx)
        .await
}

pub async fn rechecks(
    database: &Database,
    batch_id: Uuid,
    page: &Page,
) -> Result<Option<Listed<RecheckKept>>, sqlx::Error> {
    let found: Vec<RecheckKept> = sqlx::query_as(KEPT)
        .bind(batch_id)
        .bind(page.before)
        .bind(page.one_more())
        .fetch_all(database.pool())
        .await?;
    if found.is_empty() && !is_known(database, batch_id).await? {
        return Ok(None);
    }
    Ok(Some(page.cut(found, |kept| kept.recheck.recheck_id)))
}

pub async fn is_known(database: &Database, batch_id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM payout_batch_draft WHERE batch_id = $1)")
        .bind(batch_id)
        .fetch_one(database.pool())
        .await
}
