use jaypay_business_zone::BusinessZone;
use jaypay_common::database::Database;
use jaypay_id::PayoutPublicId;
use serde::Deserialize;
use sqlx::{FromRow, PgConnection, Postgres, Transaction};
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use super::payout_control::{Control, WAIT_OF_A_PAYOUT, hold_for_a_batch, wait_at_most};
use crate::{
    application::Books,
    domain::{
        CURRENCY, PayoutBlockedBy, PayoutGate,
        payout_batch::{
            BatchStanding, BatchVerdict, BatchWaits, Exposure, ReturnedBatch, attempt_key,
            first_wait,
        },
    },
};

mod draft;
mod evidence;
pub mod limit;
pub mod posting;
pub mod recheck;
pub mod release;
mod work;
pub use draft::Draft;
use draft::{close_the_target, open_draft};
pub use evidence::{EvidenceAnswer, EvidenceTerms, take_evidence};
use work::unfinished_besides;

pub const PAYMENTS_A_PAGE: i64 = 1_000;

pub struct BatchAsked {
    pub merchant_id: i64,
    pub payout_day: Date,
    pub account_id: i64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Coming {
    pub payments: i64,
    pub amount: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct Batch {
    pub batch_id: Uuid,
    pub merchant_id: i64,
    pub payout_day: Date,
    pub amount: i64,
    pub payments: i64,
    pub made_at: OffsetDateTime,
    pub closed_at: Option<OffsetDateTime>,
    pub closed_as: Option<String>,
    pub of_the_account: Option<bool>,
    pub transaction_number: Option<i64>,
    pub return_number: Option<i64>,
    #[sqlx(json(nullable))]
    pub held: Option<Held>,
    #[sqlx(json)]
    pub work: Vec<Work>,
    pub waits_for: Option<Uuid>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Work {
    pub kind: String,
    pub payments: i64,
    pub amount: i64,
    #[serde(with = "time::serde::rfc3339")]
    pub queued_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub served_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    pub done_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub stopped_at: Option<OffsetDateTime>,
    pub stopped_because: Option<String>,
    pub stopped_at_payment: Option<i64>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Held {
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
    pub number: i64,
    pub because: String,
    pub told_kind: String,
    pub told_number: Option<i64>,
}

pub enum BatchAnswer {
    Ready {
        amount: i64,
    },
    Making(Draft),
    OfTheDay(Batch),
    Open(Batch),
    NothingToSend,
    Waits {
        reason: BatchWaits,
        since: OffsetDateTime,
        amount: i64,
        waits_for: Option<Uuid>,
    },
    Blocked,
    NotToday,
    ControlNotRead,
}

#[derive(Debug, FromRow)]
pub struct BatchPayment {
    pub payment_id: i64,
    pub sent: i64,
}

macro_rules! batch_columns {
    () => {
        "batch_id, merchant_id, payout_day, amount, payments, made_at, closed_at, closed_as, of_the_account, \
           (SELECT transaction_number FROM payout_batch_evidence e WHERE e.batch_id = payout_batch.batch_id \
              AND kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION')) AS transaction_number, \
           (SELECT transaction_number FROM payout_batch_evidence e WHERE e.batch_id = payout_batch.batch_id \
              AND kind = 'RETURN') AS return_number, \
           (SELECT jsonb_build_object('since', recorded_at, 'number', hold_number, 'because', held_because, \
                     'told_kind', told_kind, 'told_number', told_number) \
            FROM payout_batch_evidence e WHERE e.batch_id = payout_batch.batch_id AND kind = 'HOLD' AND ended_at IS NULL \
            ORDER BY hold_number LIMIT 1) AS held, \
           (SELECT coalesce(jsonb_agg(w ORDER BY w.queued_at, w.kind), '[]') \
            FROM payout_batch_work w WHERE w.batch_id = payout_batch.batch_id) AS work, \
           (SELECT w.batch_id FROM payout_batch_work w JOIN payout_batch other USING (batch_id) \
            WHERE other.merchant_id = payout_batch.merchant_id AND other.batch_id <> payout_batch.batch_id \
              AND w.done_at IS NULL AND payout_batch.closed_at IS NULL \
              AND NOT EXISTS (SELECT 1 FROM payout_batch_reservation r WHERE r.batch_id = payout_batch.batch_id) \
            ORDER BY w.queued_at LIMIT 1) AS waits_for"
    };
}

async fn begin(database: &Database) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = database.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

async fn lock_merchant(tx: &mut PgConnection, merchant_id: i64) -> Result<(), sqlx::Error> {
    wait_at_most(tx, WAIT_OF_A_PAYOUT).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-batch'), hashtext($1))")
        .bind(merchant_id.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(())
}

pub(super) async fn lock_the_order(
    tx: &mut PgConnection,
    merchant_id: i64,
) -> Result<(), sqlx::Error> {
    wait_at_most(tx, WAIT_OF_A_PAYOUT).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-batch-order'), hashtext($1))")
        .bind(merchant_id.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(())
}

pub async fn readiness(
    database: &Database,
    zone: &BusinessZone,
    asked: &BatchAsked,
    coming: Coming,
) -> Result<BatchAnswer, sqlx::Error> {
    let mut tx = begin(database).await?;
    let answer = match standing(&mut tx, zone, asked, Asks::Readiness(coming)).await? {
        Stands::Answered(answer) => *answer,
        Stands::Ready { amount, .. } => BatchAnswer::Ready { amount },
    };
    tx.commit().await?;
    Ok(answer)
}

pub async fn make(
    database: &Database,
    zone: &BusinessZone,
    asked: &BatchAsked,
) -> Result<BatchAnswer, sqlx::Error> {
    let mut tx = begin(database).await?;
    let answer = match standing(&mut tx, zone, asked, Asks::TheBatch).await? {
        Stands::Answered(answer) => *answer,
        Stands::Ready {
            recorded,
            incarnation,
            ..
        } => {
            let batch_id = PayoutPublicId::generate().as_uuid();
            BatchAnswer::Making(
                close_the_target(
                    &mut tx,
                    zone.name(),
                    asked,
                    batch_id,
                    &recorded,
                    incarnation,
                )
                .await?,
            )
        }
    };
    tx.commit().await?;
    Ok(answer)
}

#[derive(Clone, Copy)]
enum Asks {
    Readiness(Coming),
    TheBatch,
}

enum Stands {
    Answered(Box<BatchAnswer>),
    Ready {
        recorded: Recorded,
        amount: i64,
        incarnation: Uuid,
    },
}

impl Stands {
    fn answered(answer: BatchAnswer) -> Self {
        Self::Answered(Box::new(answer))
    }
}

#[derive(FromRow)]
struct Recorded {
    payments: i64,
    amount: i64,
    through_order: i64,
    of_another_incarnation: bool,
}

async fn standing(
    tx: &mut PgConnection,
    zone: &BusinessZone,
    asked: &BatchAsked,
    asks: Asks,
) -> Result<Stands, sqlx::Error> {
    let merchant = asked.merchant_id.to_string();
    let Some((control, gate)) = hold_for_a_batch(tx, &merchant).await? else {
        return Ok(Stands::answered(BatchAnswer::ControlNotRead));
    };
    lock_merchant(tx, asked.merchant_id).await?;
    if let Some(batch) = batch_in_the_way(tx, asked).await? {
        let answer = if batch.payout_day == asked.payout_day {
            BatchAnswer::OfTheDay(batch)
        } else {
            BatchAnswer::Open(batch)
        };
        return Ok(Stands::answered(answer));
    }
    if let Some(draft) = open_draft(tx, asked.merchant_id).await? {
        return Ok(Stands::answered(if draft.stopped {
            let reason = BatchWaits::DraftStopped;
            BatchAnswer::Waits {
                since: keep_waiting(tx, asked.merchant_id, reason, draft.of_amount).await?,
                reason,
                amount: draft.of_amount,
                waits_for: None,
            }
        } else {
            BatchAnswer::Making(draft)
        }));
    }
    let (coming, needs_a_reading) = match (asks, gate) {
        (Asks::Readiness(coming), PayoutGate::Open) => (coming, false),
        (Asks::Readiness(coming), PayoutGate::Blocked(PayoutBlockedBy::EvidenceTooOld)) => {
            (coming, true)
        }
        (Asks::TheBatch, PayoutGate::Open) => (Coming::default(), false),
        (_, PayoutGate::Blocked(_) | PayoutGate::NotRead) => {
            return Ok(Stands::answered(BatchAnswer::Blocked));
        }
    };
    let today: bool = sqlx::query_scalar("SELECT (now() AT TIME ZONE $1)::date = $2")
        .bind(zone.name())
        .bind(asked.payout_day)
        .fetch_one(&mut *tx)
        .await?;
    if !today {
        return Ok(Stands::answered(BatchAnswer::NotToday));
    }
    lock_the_order(tx, asked.merchant_id).await?;
    let recorded = recorded(tx, asked.merchant_id, control).await?;
    let (standing, unfinished) = standing_of(
        tx,
        asked.merchant_id,
        asked.account_id,
        &recorded,
        coming,
        None,
    )
    .await?;
    Ok(match standing.verdict() {
        BatchVerdict::Waits { reason, amount } => Stands::answered(BatchAnswer::Waits {
            since: keep_waiting(tx, asked.merchant_id, reason, amount).await?,
            reason,
            amount,
            waits_for: unfinished.filter(|_| reason == BatchWaits::LastBatchUnfinished),
        }),
        BatchVerdict::NothingToSend => {
            stop_waiting(tx, asked.merchant_id).await?;
            Stands::answered(BatchAnswer::NothingToSend)
        }
        BatchVerdict::Ready { .. } if needs_a_reading => Stands::answered(BatchAnswer::Blocked),
        BatchVerdict::Ready { amount } => {
            stop_waiting(tx, asked.merchant_id).await?;
            Stands::Ready {
                recorded,
                amount,
                incarnation: control.incarnation,
            }
        }
    })
}

pub const RETURNED_AND_FREE: &str = "SELECT back.batch_id, granted.account_id AS sent_to, \
       told.return_request_id \
     FROM payout_batch back \
     JOIN payout_batch_evidence told ON told.batch_id = back.batch_id AND told.kind = 'RETURN' \
     LEFT JOIN payout_batch_reservation granted ON granted.batch_id = back.batch_id \
     WHERE back.merchant_id = $1 AND back.closed_as = 'MOVED' AND back.batch_id IS DISTINCT FROM $2 \
       AND EXISTS (SELECT 1 FROM payout_batch_item sent \
                   WHERE sent.batch_id = back.batch_id \
                     AND NOT EXISTS (SELECT 1 FROM payout_batch_item i \
                                     WHERE i.payment_id = sent.payment_id AND i.released_at IS NULL \
                                       AND i.batch_id IS DISTINCT FROM $2)) \
     ORDER BY back.batch_id";

pub const SENT_BEFORE: &str = "SELECT DISTINCT ON (back.batch_id) back.batch_id, granted.account_id AS sent_to, \
       told.return_request_id \
     FROM payout_batch_item mine \
     JOIN payout_batch_item sent ON sent.payment_id = mine.payment_id AND sent.batch_id <> mine.batch_id \
     JOIN payout_batch back ON back.batch_id = sent.batch_id AND back.closed_as = 'MOVED' \
     LEFT JOIN payout_batch_reservation granted ON granted.batch_id = back.batch_id \
     LEFT JOIN payout_batch_evidence told ON told.batch_id = back.batch_id AND told.kind = 'RETURN' \
     WHERE mine.batch_id = $1 ORDER BY back.batch_id";

#[derive(FromRow)]
struct SentBack {
    sent_to: Option<i64>,
    return_request_id: Option<String>,
}

async fn returned(
    tx: &mut PgConnection,
    sent_back: Vec<SentBack>,
) -> Result<Vec<ReturnedBatch>, sqlx::Error> {
    let mut returned = Vec::with_capacity(sent_back.len());
    for batch in sent_back {
        let on_the_statement = match &batch.return_request_id {
            Some(request_id) => {
                sqlx::query_scalar(release::MATCHES_ITS_LINES)
                    .bind(CURRENCY)
                    .bind(request_id)
                    .fetch_one(&mut *tx)
                    .await?
            }
            None => false,
        };
        returned.push(ReturnedBatch {
            on_the_statement: on_the_statement && batch.sent_to.is_some(),
            sent_to: batch.sent_to.unwrap_or_default(),
        });
    }
    Ok(returned)
}

async fn standing_of(
    tx: &mut PgConnection,
    merchant_id: i64,
    account_id: i64,
    recorded: &Recorded,
    coming: Coming,
    of_the_draft: Option<Uuid>,
) -> Result<(BatchStanding, Option<Uuid>), sqlx::Error> {
    let sent_back = sqlx::query_as(RETURNED_AND_FREE)
        .bind(merchant_id)
        .bind(of_the_draft)
        .fetch_all(&mut *tx)
        .await?;
    let returned = returned(tx, sent_back).await?;
    let receivable = tx
        .receivable_of(&merchant_id.to_string())
        .await
        .map_err(|_| sqlx::Error::Protocol("Could not read what the merchant owes".into()))?;
    let unfinished = unfinished_besides(tx, merchant_id, None).await?;
    let standing = BatchStanding {
        payments: recorded.payments.saturating_add(coming.payments),
        recorded: recorded.amount,
        coming: coming.amount,
        receivable,
        maximum: maximum_of(tx, merchant_id).await?,
        held: held(tx, merchant_id).await?,
        last_unfinished: unfinished.is_some(),
        refused_for_this_account: refused_for(tx, merchant_id, account_id).await?,
        returned: first_wait(returned, account_id),
        of_another_incarnation: recorded.of_another_incarnation,
    };
    Ok((standing, unfinished))
}

async fn batch_in_the_way(
    tx: &mut PgConnection,
    asked: &BatchAsked,
) -> Result<Option<Batch>, sqlx::Error> {
    sqlx::query_as(concat!(
        "SELECT ",
        batch_columns!(),
        " FROM payout_batch WHERE merchant_id = $1 AND (payout_day = $2 OR closed_at IS NULL) \
          ORDER BY payout_day = $2 DESC LIMIT 1"
    ))
    .bind(asked.merchant_id)
    .bind(asked.payout_day)
    .fetch_optional(tx)
    .await
}

async fn recorded(
    tx: &mut PgConnection,
    merchant_id: i64,
    control: Control,
) -> Result<Recorded, sqlx::Error> {
    sqlx::query_as(
        "SELECT count(*) AS payments, least(coalesce(sum(sent), 0), 9223372036854775807)::bigint AS amount, \
           coalesce(max(listed.batch_order), 0) AS through_order, \
           coalesce(bool_or(control_incarnation IS DISTINCT FROM $2), false) AS of_another_incarnation \
         FROM payout_batch_input listed JOIN payout_obligation o USING (payment_id) \
         WHERE listed.merchant_id = $1 AND o.merchant_id = $1 AND sent > 0 \
           AND NOT EXISTS (SELECT 1 FROM payout_batch_item i \
                           WHERE i.payment_id = o.payment_id AND i.released_at IS NULL)",
    )
    .bind(merchant_id)
    .bind(control.incarnation)
    .fetch_one(tx)
    .await
}

async fn maximum_of(tx: &mut PgConnection, merchant_id: i64) -> Result<i64, sqlx::Error> {
    let maximum = sqlx::query_scalar(
        "SELECT maximum FROM payout_merchant_limit \
         WHERE currency = $1 AND (merchant_id = $2 OR merchant_id IS NULL) \
         ORDER BY merchant_id NULLS LAST LIMIT 1",
    )
    .bind(CURRENCY)
    .bind(merchant_id)
    .fetch_optional(tx)
    .await?;
    Ok(maximum.unwrap_or(0))
}

async fn held(tx: &mut PgConnection, merchant_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM payout_batch_evidence JOIN payout_batch USING (batch_id) \
         WHERE kind = 'HOLD' AND ended_at IS NULL AND merchant_id = $1)",
    )
    .bind(merchant_id)
    .fetch_one(tx)
    .await
}

async fn refused_for(
    tx: &mut PgConnection,
    merchant_id: i64,
    account_id: i64,
) -> Result<bool, sqlx::Error> {
    let refused = sqlx::query_scalar(
        "SELECT r.account_id IS NULL OR r.account_id = $2 \
         FROM payout_batch b LEFT JOIN payout_batch_reservation r USING (batch_id) \
         WHERE b.merchant_id = $1 AND b.of_the_account ORDER BY b.payout_day DESC LIMIT 1",
    )
    .bind(merchant_id)
    .bind(account_id)
    .fetch_optional(tx)
    .await?;
    Ok(refused.unwrap_or(false))
}

async fn keep_waiting(
    tx: &mut PgConnection,
    merchant_id: i64,
    reason: BatchWaits,
    amount: i64,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO payout_batch_wait AS kept (merchant_id, reason, since, amount) \
         VALUES ($1, $2, now(), $3) \
         ON CONFLICT (merchant_id) DO UPDATE SET reason = EXCLUDED.reason, amount = EXCLUDED.amount, \
           since = CASE WHEN kept.reason = EXCLUDED.reason THEN kept.since ELSE EXCLUDED.since END \
         RETURNING since",
    )
    .bind(merchant_id)
    .bind(reason.name())
    .bind(amount)
    .fetch_one(tx)
    .await
}

async fn stop_waiting(tx: &mut PgConnection, merchant_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM payout_batch_wait WHERE merchant_id = $1")
        .bind(merchant_id)
        .execute(tx)
        .await?;
    Ok(())
}

pub async fn read(
    database: &Database,
    batch_id: Uuid,
    after: i64,
    limit: i64,
) -> Result<Option<(Batch, Vec<BatchPayment>)>, sqlx::Error> {
    let Some(batch) = sqlx::query_as(concat!(
        "SELECT ",
        batch_columns!(),
        " FROM payout_batch WHERE batch_id = $1"
    ))
    .bind(batch_id)
    .fetch_optional(database.pool())
    .await?
    else {
        return Ok(None);
    };
    let payments = sqlx::query_as(
        "SELECT payment_id, sent FROM payout_batch_item WHERE batch_id = $1 AND payment_id > $2 \
         ORDER BY payment_id LIMIT $3",
    )
    .bind(batch_id)
    .bind(after)
    .bind(limit)
    .fetch_all(database.pool())
    .await?;
    Ok(Some((batch, payments)))
}

pub struct BatchDispatch {
    pub batch_id: Uuid,
    pub merchant_id: i64,
    pub account_id: i64,
    pub payout_day: Date,
    pub amount: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchGrant {
    Granted { control_revision: i64 },
    InquireOnly,
    Refused,
}

pub async fn grant(
    database: &Database,
    seen: Control,
    asked: &BatchDispatch,
) -> Result<BatchGrant, sqlx::Error> {
    let mut tx = begin(database).await?;
    let answer = granted(&mut tx, seen, asked).await?;
    tx.commit().await?;
    Ok(answer)
}

#[derive(FromRow)]
struct Reserved {
    account_id: i64,
    incarnation: Uuid,
    control_revision: i64,
}

async fn granted(
    tx: &mut PgConnection,
    seen: Control,
    asked: &BatchDispatch,
) -> Result<BatchGrant, sqlx::Error> {
    let Some((control, gate)) = hold_for_a_batch(tx, &asked.merchant_id.to_string()).await? else {
        return Ok(BatchGrant::Refused);
    };
    let open_now = gate == PayoutGate::Open && seen == control;
    lock_merchant(tx, asked.merchant_id).await?;
    let Some(closed) = sqlx::query_scalar::<_, bool>(
        "SELECT closed_at IS NOT NULL FROM payout_batch \
         WHERE batch_id = $1 AND merchant_id = $2 AND amount = $3 AND currency = $4 AND payout_day = $5",
    )
    .bind(asked.batch_id)
    .bind(asked.merchant_id)
    .bind(asked.amount)
    .bind(CURRENCY)
    .bind(asked.payout_day)
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(BatchGrant::Refused);
    };
    let held = held(tx, asked.merchant_id).await?;
    let reserved: Option<Reserved> = sqlx::query_as(
        "SELECT account_id, incarnation, control_revision FROM payout_batch_reservation WHERE batch_id = $1",
    )
    .bind(asked.batch_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(reserved) = reserved {
        return Ok(if reserved.account_id != asked.account_id {
            BatchGrant::Refused
        } else if closed || held || !may_leave_again(tx, asked).await? {
            BatchGrant::InquireOnly
        } else if open_now && reserved.incarnation == control.incarnation {
            BatchGrant::Granted {
                control_revision: reserved.control_revision,
            }
        } else {
            BatchGrant::Refused
        });
    }
    if closed
        || held
        || !open_now
        || unfinished_besides(tx, asked.merchant_id, Some(asked.batch_id))
            .await?
            .is_some()
        || !holds_its_payouts(tx, asked.batch_id, control).await?
    {
        return Ok(BatchGrant::Refused);
    }
    if !may_leave_again(tx, asked).await? {
        return Ok(BatchGrant::Refused);
    }
    let Some(round_id) = charge(tx, asked, control).await? else {
        return Ok(BatchGrant::Refused);
    };
    sqlx::query(
        "INSERT INTO payout_batch_reservation \
         (batch_id, attempt_key, account_id, amount, incarnation, control_revision, round_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(asked.batch_id)
    .bind(attempt_key(asked.batch_id))
    .bind(asked.account_id)
    .bind(asked.amount)
    .bind(control.incarnation)
    .bind(control.revision)
    .bind(round_id)
    .execute(tx)
    .await?;
    Ok(BatchGrant::Granted {
        control_revision: control.revision,
    })
}

async fn may_leave_again(
    tx: &mut PgConnection,
    asked: &BatchDispatch,
) -> Result<bool, sqlx::Error> {
    let sent_before = sqlx::query_as(SENT_BEFORE)
        .bind(asked.batch_id)
        .fetch_all(&mut *tx)
        .await?;
    Ok(returned(tx, sent_before)
        .await?
        .into_iter()
        .all(|back| back.may_leave_again_to(asked.account_id)))
}

async fn holds_its_payouts(
    tx: &mut PgConnection,
    batch_id: Uuid,
    control: Control,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) = b.payments AND coalesce(sum(i.sent), 0) = b.amount \
           AND coalesce(bool_and(i.released_at IS NULL AND listed.payment_id IS NOT NULL AND o.provenance = 'LIVE' \
             AND o.merchant_id = b.merchant_id AND o.sent = i.sent AND o.currency = b.currency \
             AND o.control_incarnation = $2 AND o.control_revision <= $3 \
             AND i.sent_again = EXISTS (SELECT 1 FROM payout_batch_item before \
               JOIN payout_batch moved USING (batch_id) \
               WHERE before.payment_id = i.payment_id AND before.batch_id <> i.batch_id \
                 AND moved.closed_as = 'MOVED') \
             AND NOT EXISTS (SELECT 1 FROM payout_batch_item before \
               JOIN payout_batch moved USING (batch_id) \
               WHERE before.payment_id = i.payment_id AND before.batch_id <> i.batch_id \
                 AND moved.closed_as = 'MOVED' \
                 AND (before.released_at IS NULL OR NOT EXISTS (SELECT 1 FROM ledger_entry \
                   WHERE entry_key = 'returned:' || o.entry_key || CASE WHEN before.sent_again \
                     THEN ':batch:' || before.batch_id::text ELSE '' END))) \
             AND (i.sent_again OR NOT EXISTS (SELECT 1 FROM ledger_entry \
               WHERE entry_key = 'returned:' || o.entry_key)) \
             AND NOT EXISTS (SELECT 1 FROM ledger_entry WHERE entry_key = 'confirmed:' || o.entry_key \
               || CASE WHEN i.sent_again THEN ':batch:' || i.batch_id::text ELSE '' END) \
             AND NOT EXISTS (SELECT 1 FROM ledger_command WHERE scope = 'PAYOUT_CONFIRMATION' \
               AND business_id = o.payment_id::text \
                 || CASE WHEN i.sent_again THEN ':batch:' || i.batch_id::text ELSE '' END)), false) \
         FROM payout_batch b LEFT JOIN payout_batch_item i USING (batch_id) \
         LEFT JOIN payout_obligation o USING (payment_id) \
         LEFT JOIN payout_batch_input listed USING (payment_id) \
         WHERE b.batch_id = $1 GROUP BY b.batch_id",
    )
    .bind(batch_id)
    .bind(control.incarnation)
    .bind(control.revision)
    .fetch_one(tx)
    .await
}

async fn charge(
    tx: &mut PgConnection,
    asked: &BatchDispatch,
    control: Control,
) -> Result<Option<i64>, sqlx::Error> {
    let Some((round_id, round, unresolved)) = sqlx::query_as::<_, (i64, i64, i64)>(
        "SELECT round_id, round_amount, unresolved_amount FROM payout_usage \
         WHERE currency = $1 AND incarnation = $2 FOR UPDATE",
    )
    .bind(CURRENCY)
    .bind(control.incarnation)
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    let limit = sqlx::query_as::<_, (i64, i64)>(
        "SELECT round_amount, unresolved_amount FROM payout_total_limit WHERE currency = $1",
    )
    .bind(CURRENCY)
    .fetch_optional(&mut *tx)
    .await?
    .map_or_else(Exposure::default, |(round, unresolved)| Exposure {
        round,
        unresolved,
    });
    if asked.amount > maximum_of(tx, asked.merchant_id).await? {
        return Ok(None);
    }
    let Some(used) = (Exposure { round, unresolved }).charged(asked.amount, limit) else {
        return Ok(None);
    };
    sqlx::query(
        "UPDATE payout_usage SET round_amount = $2, unresolved_amount = $3 WHERE currency = $1",
    )
    .bind(CURRENCY)
    .bind(used.round)
    .bind(used.unresolved)
    .execute(tx)
    .await?;
    Ok(Some(round_id))
}
