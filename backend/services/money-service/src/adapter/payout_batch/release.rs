use jaypay_business_zone::BusinessZone;
use jaypay_common::{
    approval::{Approval, Needed, Why, satisfied},
    approval_book::{ApprovalRequest, CarriedOut, NewApproval, Opened, carried_out_in, open_in},
    database::Database,
    jobs::Asked,
    paging::{Listed, Page},
};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use time::{Date, OffsetDateTime};
use tracing::info;
use uuid::Uuid;

use super::{
    begin,
    evidence::{OPEN_HOLDS, change_unresolved, taken},
    lock_merchant,
    recheck::is_known,
};
use crate::domain::{
    CURRENCY,
    payout_batch::{
        BatchEvidence, BatchOutcome, HeldBatch, OnTheStatements, Seen, SentBack, StatementDays,
        Statements, Unmet, attempt_key,
    },
};

pub const ACTION: &str = "PAYOUT_HOLD_RELEASE";
const SUBJECT: &str = "money:payout-hold:";
const NOT_HELD: &str = "PAYOUT_BATCH_NOT_HELD";
const NEW_CONTRADICTION: &str = "NEW_CONTRADICTION";
const CLOSED_MEANWHILE: &str = "PAYOUT_BATCH_CLOSED_MEANWHILE";
const CANCELLED: &str = "CANCELLED";

const MERCHANT: &str = "SELECT merchant_id FROM payout_batch WHERE batch_id = $1";

const STANDS: &str = "SELECT b.merchant_id, b.amount, b.closed_as, \
       outcome.transaction_number AS outcome_number, back.return_request_id, \
       (coalesce(granted.recorded_at, b.made_at) AT TIME ZONE $2)::date AS granted_on, \
       (SELECT count(*) FROM payout_batch_evidence hold WHERE hold.batch_id = b.batch_id \
          AND hold.kind = 'HOLD' AND hold.ended_at IS NULL \
          AND hold.held_because <> 'PAYOUTS_DO_NOT_MATCH') AS open_holds, \
       (SELECT max(hold.hold_number) FROM payout_batch_evidence hold \
        WHERE hold.batch_id = b.batch_id AND hold.kind = 'HOLD') AS last_hold, \
       (SELECT (max(hold.recorded_at) AT TIME ZONE $2)::date FROM payout_batch_evidence hold \
        WHERE hold.batch_id = b.batch_id AND hold.kind = 'HOLD') AS last_held_on, \
       (SELECT hold.told_sent_back FROM payout_batch_evidence hold \
        WHERE hold.batch_id = b.batch_id AND hold.kind = 'HOLD' AND hold.told_hold IS NOT NULL \
        ORDER BY hold.told_hold DESC LIMIT 1) AS sent_back_as_banking_last_said, \
       (SELECT hold.told_cancelled_number FROM payout_batch_evidence hold \
        WHERE hold.batch_id = b.batch_id AND hold.kind = 'HOLD' AND hold.told_hold IS NOT NULL \
          AND NOT EXISTS (SELECT 1 FROM payout_batch_evidence moved \
                          WHERE moved.batch_id = b.batch_id AND moved.kind = 'HOLD' \
                            AND moved.ended_at IS NULL AND moved.told_kind IN ('MOVEMENT', 'RETURN')) \
        ORDER BY hold.told_hold DESC LIMIT 1) AS cancelled_number, \
       EXISTS (SELECT 1 FROM payout_batch_work work \
               WHERE work.batch_id = b.batch_id AND work.stopped_at IS NOT NULL) AS payments_stopped \
     FROM payout_batch b \
     LEFT JOIN payout_batch_reservation granted USING (batch_id) \
     LEFT JOIN payout_batch_evidence outcome ON outcome.batch_id = b.batch_id \
       AND outcome.kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION') \
     LEFT JOIN payout_batch_evidence back ON back.batch_id = b.batch_id AND back.kind = 'RETURN' \
     WHERE b.batch_id = $1";

const EVERY_DAY_TAKEN: &str = "SELECT EXISTS (SELECT 1 FROM cash_genesis WHERE currency = $1) \
       AND NOT EXISTS ( \
         SELECT 1 FROM cash_genesis genesis, generate_series($2::date, $3::date, interval '1 day') AS day (day) \
         WHERE genesis.currency = $1 AND NOT EXISTS ( \
           SELECT 1 FROM cash_statement_taken taken \
           WHERE taken.account = genesis.account AND taken.currency = genesis.currency \
             AND taken.statement_day = day.day::date \
             AND taken.revision = (SELECT max(pin.revision) FROM cash_statement_pin pin \
               WHERE pin.account = genesis.account AND pin.currency = genesis.currency \
                 AND pin.statement_day = day.day::date)))";

pub const MATCHES_ITS_LINES: &str = "SELECT EXISTS (SELECT 1 FROM cash_genesis genesis \
         JOIN cash_allocation_bank line ON line.account = genesis.account AND line.currency = genesis.currency \
         WHERE genesis.currency = $1 AND line.request_id = $2) \
       AND NOT EXISTS (SELECT 1 FROM cash_genesis genesis \
         JOIN cash_item item ON item.account = genesis.account AND item.currency = genesis.currency \
         WHERE genesis.currency = $1 AND item.side IN ('LEDGER', 'BANK') AND item.request_id = $2 \
           AND item.closed_at IS NULL) \
       AND NOT EXISTS (SELECT 1 FROM cash_genesis genesis \
         JOIN cash_item item ON item.account = genesis.account AND item.currency = genesis.currency \
         WHERE genesis.currency = $1 AND item.side = 'BANK' AND item.request_id = $2 \
           AND item.detail IN ('ALLOCATED_LINE_CHANGED', 'ALLOCATED_LINE_WITHDRAWN', 'LINE_WITHDRAWN')) \
       AND NOT EXISTS (SELECT 1 FROM cash_genesis genesis \
         JOIN cash_allocation_bank line ON line.account = genesis.account AND line.currency = genesis.currency \
         JOIN cash_item item ON item.account = line.account AND item.currency = line.currency \
           AND item.transaction_number = line.transaction_number \
         WHERE genesis.currency = $1 AND line.request_id = $2 \
           AND (item.closed_at IS NULL \
             OR item.detail IN ('ALLOCATED_LINE_CHANGED', 'ALLOCATED_LINE_WITHDRAWN', 'LINE_WITHDRAWN')))";

pub const NAMES_THE_REQUEST: &str = "SELECT EXISTS (SELECT 1 FROM cash_genesis genesis \
         JOIN cash_item item ON item.account = genesis.account AND item.currency = genesis.currency \
         WHERE genesis.currency = $1 AND item.side = 'BANK' AND item.request_id = $2) \
       OR EXISTS (SELECT 1 FROM cash_genesis genesis \
         JOIN cash_item item ON item.account = genesis.account AND item.currency = genesis.currency \
         WHERE genesis.currency = $1 AND item.transaction_number = $3) \
       OR EXISTS (SELECT 1 FROM cash_genesis genesis \
         JOIN cash_allocation kept ON kept.account = genesis.account AND kept.currency = genesis.currency \
         WHERE genesis.currency = $1 AND kept.request_id = $2) \
       OR EXISTS (SELECT 1 FROM cash_genesis genesis \
         JOIN cash_allocation_bank line ON line.account = genesis.account AND line.currency = genesis.currency \
         WHERE genesis.currency = $1 AND line.request_id = $2) \
       OR EXISTS (SELECT 1 FROM cash_genesis genesis \
         JOIN cash_allocation_bank line ON line.account = genesis.account AND line.currency = genesis.currency \
         WHERE genesis.currency = $1 AND line.transaction_number = $3)";

const NUMBER_OF_ANOTHER_EVIDENCE: &str =
    "SELECT EXISTS (SELECT 1 FROM payout_batch_evidence WHERE transaction_number = $1)";

const ASKED_BEFORE: &str = "SELECT release.release_id, release.approval_id, release.through_hold, release.asked_at, \
       asked.requested_by, asked.reason_code, asked.reason, asked.reference \
     FROM payout_batch_hold_release release JOIN approval_request asked USING (approval_id) \
     WHERE release.batch_id = $1 AND release.request_key = $2";

const RECORD: &str = "INSERT INTO payout_batch_hold_release \
       (batch_id, approval_id, request_key, through_hold, closed_as, returned, closes_as, asked_at) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, clock_timestamp()) RETURNING release_id, asked_at";

const APPROVED: &str = "SELECT release.release_id, release.batch_id, release.through_hold, release.closes_as, \
       asked.status, \
       asked.needed, asked.requested_by, asked.outcome \
     FROM payout_batch_hold_release release JOIN approval_request asked USING (approval_id) \
     WHERE release.approval_id = $1 FOR UPDATE OF asked";

const REVIEWERS: &str = "SELECT staff, decision = 'APPROVED_AS_ADMIN' FROM approval_decision \
     WHERE approval_id = $1 AND decision IN ('APPROVED', 'APPROVED_AS_ADMIN') AND btrim(staff) <> ''";

const RELEASE: &str = "UPDATE payout_batch_evidence \
     SET ended_at = clock_timestamp(), ended_because = 'RELEASED', ended_by_release = $2 \
     WHERE batch_id = $1 AND kind = 'HOLD' AND ended_at IS NULL AND held_because <> 'PAYOUTS_DO_NOT_MATCH' \
       AND hold_number <= $3";

const STOP_WAITING_FOR_THE_HOLD: &str = "DELETE FROM payout_batch_wait wait \
     WHERE wait.merchant_id = $1 AND wait.reason = 'HELD_BY_EVIDENCE' AND NOT EXISTS ( \
       SELECT 1 FROM payout_batch_evidence hold JOIN payout_batch batch USING (batch_id) \
       WHERE hold.kind = 'HOLD' AND hold.ended_at IS NULL AND batch.merchant_id = wait.merchant_id)";

const OPEN_REQUEST: &str = "SELECT release.approval_id, release.through_hold, asked.status, release.asked_at \
     FROM payout_batch_hold_release release JOIN approval_request asked USING (approval_id) \
     WHERE release.batch_id = $1 AND asked.status IN ('WAITING', 'APPROVED')";

const HOLDS: &str = "SELECT hold.hold_number, hold.recorded_at, hold.held_because, hold.told_kind, \
       hold.told_number, hold.told_hold, hold.ended_at, hold.ended_because, \
       release.approval_id, release.through_hold, asked.requested_by, \
       (SELECT string_agg(decided.staff, ', ' ORDER BY decided.decision_id) FROM approval_decision decided \
        WHERE decided.approval_id = release.approval_id \
          AND decided.decision IN ('APPROVED', 'APPROVED_AS_ADMIN')) AS approved_by \
     FROM payout_batch_evidence hold \
     LEFT JOIN payout_batch_hold_release release ON release.release_id = hold.ended_by_release \
     LEFT JOIN approval_request asked USING (approval_id) \
     WHERE hold.batch_id = $1 AND hold.kind = 'HOLD' AND ($2::bigint IS NULL OR hold.hold_number < $2) \
     ORDER BY hold.hold_number DESC LIMIT $3";

#[derive(Clone)]
pub struct Releases {
    database: Database,
    zone: BusinessZone,
}

#[derive(FromRow)]
struct Stands {
    merchant_id: i64,
    amount: i64,
    closed_as: Option<String>,
    outcome_number: Option<i64>,
    return_request_id: Option<String>,
    granted_on: Option<Date>,
    open_holds: i64,
    last_hold: Option<i64>,
    last_held_on: Option<Date>,
    sent_back_as_banking_last_said: Option<String>,
    cancelled_number: Option<i64>,
    payments_stopped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Releasable {
    pub open_holds: i64,
    pub last_hold: Option<i64>,
    pub unmet: Vec<Unmet>,
    pub closes_as: Option<&'static str>,
    pub statements_through: Option<Date>,
    pub asked: Option<OpenRequest>,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct OpenRequest {
    pub approval_id: i64,
    pub through_hold: i64,
    pub status: String,
    pub asked_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseAsked {
    pub release_id: i64,
    pub approval_id: i64,
    pub through_hold: i64,
    pub asked_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotAsked {
    Unknown,
    NotHeld,
    Unmet {
        unmet: Vec<Unmet>,
        statements_through: Option<Date>,
    },
    KeyOfAnotherRequest,
    AlreadyAsked(i64),
}

#[derive(Clone, Debug, FromRow)]
pub struct HoldKept {
    pub hold_number: i64,
    pub recorded_at: OffsetDateTime,
    pub held_because: String,
    pub told_kind: String,
    pub told_number: Option<i64>,
    pub told_hold: Option<i64>,
    pub ended_at: Option<OffsetDateTime>,
    pub ended_because: Option<String>,
    pub approval_id: Option<i64>,
    pub through_hold: Option<i64>,
    pub requested_by: Option<String>,
    pub approved_by: Option<String>,
}

#[derive(FromRow)]
struct Before {
    release_id: i64,
    approval_id: i64,
    through_hold: i64,
    asked_at: OffsetDateTime,
    requested_by: String,
    reason_code: String,
    reason: String,
    reference: String,
}

#[derive(FromRow)]
struct Approved {
    release_id: i64,
    batch_id: Uuid,
    through_hold: i64,
    closes_as: Option<String>,
    status: String,
    needed: String,
    requested_by: String,
    outcome: Option<String>,
}

fn subject(batch_id: Uuid) -> String {
    format!("{SUBJECT}{batch_id}")
}

fn names(unmet: &[Unmet]) -> String {
    unmet
        .iter()
        .map(|unmet| unmet.name())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Releases {
    pub fn new(database: Database, zone: BusinessZone) -> Self {
        Self { database, zone }
    }

    async fn stands_alone(
        &self,
        tx: &mut PgConnection,
        batch_id: Uuid,
    ) -> Result<Option<Stands>, sqlx::Error> {
        let merchant_id: Option<i64> = sqlx::query_scalar(MERCHANT)
            .bind(batch_id)
            .fetch_optional(&mut *tx)
            .await?;
        let Some(merchant_id) = merchant_id else {
            return Ok(None);
        };
        lock_merchant(tx, merchant_id).await?;
        self.stands(tx, batch_id).await
    }

    async fn stands(
        &self,
        tx: &mut PgConnection,
        batch_id: Uuid,
    ) -> Result<Option<Stands>, sqlx::Error> {
        sqlx::query_as(STANDS)
            .bind(batch_id)
            .bind(self.zone.name())
            .fetch_optional(tx)
            .await
    }

    async fn statements(
        &self,
        tx: &mut PgConnection,
        stands: &Stands,
    ) -> Result<(Statements, Option<Date>), sqlx::Error> {
        let (Some(granted_on), Some(last_held_on)) = (stands.granted_on, stands.last_held_on)
        else {
            return Ok((Statements::NotTaken, None));
        };
        let Ok(days) = StatementDays::of_a_batch_that_did_not_move(granted_on, last_held_on) else {
            return Ok((Statements::HolidaysNotListed, None));
        };
        let every_day_taken: bool = sqlx::query_scalar(EVERY_DAY_TAKEN)
            .bind(CURRENCY)
            .bind(days.from)
            .bind(days.through)
            .fetch_one(tx)
            .await?;
        let statements = if every_day_taken {
            Statements::Taken
        } else {
            Statements::NotTaken
        };
        Ok((statements, Some(days.through)))
    }

    async fn held(
        &self,
        tx: &mut PgConnection,
        batch_id: Uuid,
        stands: &Stands,
    ) -> Result<(HeldBatch, Option<Date>), sqlx::Error> {
        let key = attempt_key(batch_id);
        let not_moved = match (stands.closed_as.as_deref(), stands.cancelled_number) {
            (Some("MOVED"), _) | (None, None) => None,
            (Some(_), _) => Some(stands.outcome_number),
            (None, Some(cancelled)) => {
                let of_another: bool = sqlx::query_scalar(NUMBER_OF_ANOTHER_EVIDENCE)
                    .bind(cancelled)
                    .fetch_one(&mut *tx)
                    .await?;
                (!of_another).then_some(Some(cancelled))
            }
        };
        let (proven, statements_through) = match (stands.closed_as.as_deref(), not_moved) {
            (_, Some(number)) => {
                let (statements, through) = self.statements(tx, stands).await?;
                let not_moved = OnTheStatements::NotMoved {
                    statements,
                    names_the_request: sqlx::query_scalar(NAMES_THE_REQUEST)
                        .bind(CURRENCY)
                        .bind(&key)
                        .bind(number)
                        .fetch_one(&mut *tx)
                        .await?,
                };
                (Some(not_moved), through)
            }
            (Some(_), None) => {
                let return_matched = match &stands.return_request_id {
                    Some(request_id) => Some(matched(tx, request_id).await?),
                    None => None,
                };
                let moved = OnTheStatements::Moved {
                    movement_matched: matched(tx, &key).await?,
                    return_matched,
                };
                (Some(moved), None)
            }
            (None, None) => (None, None),
        };
        let held = HeldBatch {
            proven,
            sent_back_as_banking_last_said: stands
                .sent_back_as_banking_last_said
                .as_deref()
                .map_or(SentBack::Nothing, |told| {
                    SentBack::named(told).unwrap_or(SentBack::BeyondTheReturn)
                }),
            return_proven: stands.return_request_id.is_some(),
            payments_stopped: stands.payments_stopped,
        };
        Ok((held, statements_through))
    }

    pub async fn releasable(&self, batch_id: Uuid) -> Result<Option<Releasable>, sqlx::Error> {
        let mut tx = begin(&self.database).await?;
        let Some(stands) = self.stands(&mut tx, batch_id).await? else {
            return Ok(None);
        };
        let (unmet, closes_as, statements_through) = if stands.open_holds > 0 {
            let (held, through) = self.held(&mut tx, batch_id, &stands).await?;
            let closes = stands.closed_as.is_none() && held.proven.is_some();
            (held.unmet(), closes.then_some(CANCELLED), through)
        } else {
            (Vec::new(), None, None)
        };
        let asked = sqlx::query_as(OPEN_REQUEST)
            .bind(batch_id)
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some(Releasable {
            open_holds: stands.open_holds,
            last_hold: stands.last_hold,
            unmet,
            closes_as,
            statements_through,
            asked,
        }))
    }

    pub async fn ask(
        &self,
        batch_id: Uuid,
        asked: Asked<'_>,
    ) -> Result<Result<ReleaseAsked, NotAsked>, sqlx::Error> {
        let mut tx = begin(&self.database).await?;
        let Some(stands) = self.stands_alone(&mut tx, batch_id).await? else {
            return Ok(Err(NotAsked::Unknown));
        };
        let before: Option<Before> = sqlx::query_as(ASKED_BEFORE)
            .bind(batch_id)
            .bind(asked.request_key)
            .fetch_optional(&mut *tx)
            .await?;
        if let Some(before) = before {
            let by = asked.reason;
            let the_same = before.requested_by == by.staff
                && before.reason_code == by.code
                && before.reason == by.note
                && before.reference == by.reference.as_deref().unwrap_or_default();
            return Ok(if the_same {
                Ok(ReleaseAsked {
                    release_id: before.release_id,
                    approval_id: before.approval_id,
                    through_hold: before.through_hold,
                    asked_at: before.asked_at,
                })
            } else {
                Err(NotAsked::KeyOfAnotherRequest)
            });
        }
        let (Some(through_hold), true) = (stands.last_hold, stands.open_holds > 0) else {
            return Ok(Err(NotAsked::NotHeld));
        };
        let (held, statements_through) = self.held(&mut tx, batch_id, &stands).await?;
        let unmet = held.unmet();
        if !unmet.is_empty() {
            return Ok(Err(NotAsked::Unmet {
                unmet,
                statements_through,
            }));
        }
        let closed_as = stands.closed_as.as_deref();
        let closes_as = closed_as.is_none().then_some(CANCELLED);
        let returned = stands.return_request_id.is_some();
        let new = NewApproval {
            action: ACTION,
            subject: subject(batch_id),
            amount: stands.amount,
            needed: Needed::SecondPerson,
            why: Why::Amount,
            reason: asked.reason.clone(),
            detail: json!({
                "batchId": batch_id.to_string(),
                "merchantId": stands.merchant_id.to_string(),
                "throughHold": through_hold,
                "closedAs": closed_as,
                "closesAs": closes_as,
                "returned": returned,
                "currency": CURRENCY,
            }),
        };
        let approval = match open_in(&mut tx, &new).await? {
            Opened::Waiting(approval) => approval,
            Opened::AlreadyOpen(open) => return Ok(Err(NotAsked::AlreadyAsked(open))),
        };
        let (release_id, asked_at): (i64, OffsetDateTime) = sqlx::query_as(RECORD)
            .bind(batch_id)
            .bind(approval.id)
            .bind(asked.request_key)
            .bind(through_hold)
            .bind(closed_as)
            .bind(returned)
            .bind(closes_as)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        info!(
            %batch_id,
            release_id,
            approval_id = approval.id,
            through_hold,
            closes_as,
            staff = asked.reason.staff,
            "A staff member asked to release the holds of a payout batch, and another one decides"
        );
        Ok(Ok(ReleaseAsked {
            release_id,
            approval_id: approval.id,
            through_hold,
            asked_at,
        }))
    }

    pub async fn carry(&self, approval: &ApprovalRequest) -> CarriedOut {
        match self.release(approval.id).await {
            Ok(carried) => carried,
            Err(failure) => {
                jaypay_common::database::noted(&failure);
                CarriedOut::NotYet(failure.to_string())
            }
        }
    }

    async fn release(&self, approval_id: i64) -> Result<CarriedOut, sqlx::Error> {
        let overtaken = |why: &str| Ok(CarriedOut::Overtaken(why.to_owned()));
        let mut tx = begin(&self.database).await?;
        let batch_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT batch_id FROM payout_batch_hold_release WHERE approval_id = $1",
        )
        .bind(approval_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(batch_id) = batch_id else {
            return overtaken("PAYOUT_HOLD_RELEASE_UNKNOWN");
        };
        let Some(stands) = self.stands_alone(&mut tx, batch_id).await? else {
            return overtaken("PAYOUT_HOLD_RELEASE_UNKNOWN");
        };
        let approved: Approved = sqlx::query_as(APPROVED)
            .bind(approval_id)
            .fetch_one(&mut *tx)
            .await?;
        if approved.status == "CARRIED_OUT" {
            return Ok(CarriedOut::Done(approved.outcome.unwrap_or_default()));
        }
        let reviewers: Vec<Approval> = sqlx::query_as::<_, (String, bool)>(REVIEWERS)
            .bind(approval_id)
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .map(|(staff, as_admin)| Approval { staff, as_admin })
            .collect();
        let needed = Needed::parse(&approved.needed).map(|needed| needed.max(Needed::SecondPerson));
        let by_another =
            needed.is_some_and(|needed| satisfied(needed, &approved.requested_by, &reviewers));
        if approved.status != "APPROVED" || approved.batch_id != batch_id || !by_another {
            return overtaken("PAYOUT_HOLD_RELEASE_NOT_APPROVED");
        }
        if stands.open_holds == 0 {
            return overtaken(NOT_HELD);
        }
        let seen = Seen {
            through_hold: approved.through_hold,
        };
        if !seen.is_all_of(stands.last_hold) {
            return overtaken(NEW_CONTRADICTION);
        }
        if approved.closes_as.is_some() != stands.closed_as.is_none() {
            return overtaken(CLOSED_MEANWHILE);
        }
        let unmet = self.held(&mut tx, batch_id, &stands).await?.0.unmet();
        if !unmet.is_empty() {
            return overtaken(&names(&unmet));
        }
        if let (Some(_), Some(number)) = (&approved.closes_as, stands.cancelled_number) {
            let cancelled = BatchEvidence::Outcome {
                outcome: BatchOutcome::Cancelled,
                number,
            };
            if let Some(because) = taken(&mut tx, batch_id, stands.amount, true, &cancelled).await?
            {
                return overtaken(because.name());
            }
        }
        let ended = sqlx::query(RELEASE)
            .bind(batch_id)
            .bind(approved.release_id)
            .bind(approved.through_hold)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        let still_open: i64 = sqlx::query_scalar(OPEN_HOLDS)
            .bind(batch_id)
            .fetch_one(&mut *tx)
            .await?;
        if still_open == 0 {
            change_unresolved(&mut tx, batch_id, -1).await?;
        }
        sqlx::query(STOP_WAITING_FOR_THE_HOLD)
            .bind(stands.merchant_id)
            .execute(&mut *tx)
            .await?;
        let outcome = format!("payout-hold-release:{}", approved.release_id);
        if !carried_out_in(&mut tx, approval_id, &outcome).await? {
            return overtaken("PAYOUT_HOLD_RELEASE_NOT_APPROVED");
        }
        tx.commit().await?;
        info!(
            %batch_id,
            release_id = approved.release_id,
            approval_id,
            through_hold = approved.through_hold,
            holds = ended,
            closes_as = approved.closes_as,
            "The holds of a payout batch were released after a second person approved, \
             and its merchant is paid again from the next payout day"
        );
        Ok(CarriedOut::Done(outcome))
    }

    pub async fn still_fits(&self, approval: &ApprovalRequest) -> Option<bool> {
        let fits = async {
            let mut tx = begin(&self.database).await?;
            let found: Option<(Uuid, i64)> = sqlx::query_as(
                "SELECT batch_id, through_hold FROM payout_batch_hold_release WHERE approval_id = $1",
            )
            .bind(approval.id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((batch_id, through_hold)) = found else {
                return Ok(false);
            };
            let Some(stands) = self.stands(&mut tx, batch_id).await? else {
                return Ok(false);
            };
            Ok::<_, sqlx::Error>(
                stands.open_holds > 0 && Seen { through_hold }.is_all_of(stands.last_hold),
            )
        };
        fits.await.ok()
    }

    pub async fn holds(
        &self,
        batch_id: Uuid,
        page: &Page,
    ) -> Result<Option<Listed<HoldKept>>, sqlx::Error> {
        let found: Vec<HoldKept> = sqlx::query_as(HOLDS)
            .bind(batch_id)
            .bind(page.before)
            .bind(page.one_more())
            .fetch_all(self.database.pool())
            .await?;
        if found.is_empty() && !is_known(&self.database, batch_id).await? {
            return Ok(None);
        }
        Ok(Some(page.cut(found, |hold| hold.hold_number)))
    }
}

async fn matched(tx: &mut PgConnection, request_id: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(MATCHES_ITS_LINES)
        .bind(CURRENCY)
        .bind(request_id)
        .fetch_one(tx)
        .await
}
