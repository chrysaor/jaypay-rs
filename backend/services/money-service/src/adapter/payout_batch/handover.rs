use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{begin, lock_the_order, work::commands_of};
use crate::{
    adapter::payout_control::{Control, hold_for_a_batch, lock_obligation},
    application::RECORDED,
    domain::{
        CURRENCY, Entry, PayoutBlockedBy, PayoutGate,
        payout_batch::{
            HandedOverBefore, Handover, HandoverSeen, Kept, NotHandedOver, PayoutToHandOver,
        },
    },
    ledger::Command,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoverAsked {
    pub run_id: Uuid,
    pub payment_id: i64,
    pub merchant_id: i64,
    pub sent: i64,
    pub attempts: Vec<String>,
    pub staff: String,
    pub reason_code: String,
    pub reason: String,
    pub reference: Option<String>,
    pub service: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandoverAnswer {
    HandedOver { run_id: Uuid, at: OffsetDateTime },
    Refused(NotHandedOver),
    ControlNotRead,
}

#[derive(FromRow)]
struct KeptHandover {
    run_id: Uuid,
    merchant_id: i64,
    sent: i64,
    attempts: Vec<String>,
    handed_over_at: OffsetDateTime,
}

#[derive(FromRow)]
struct PayoutRead {
    debit_request_id: String,
    merchant_id: i64,
    owed: i64,
    offset_kept: i64,
    fee: Option<i64>,
    as_asked: bool,
    listed: bool,
    live_now: bool,
    granted: bool,
    settled: bool,
    claimed_as_paid_twice: bool,
}

const KEPT: &str = "SELECT run_id, merchant_id, sent, attempts, handed_over_at FROM payout_handover \
     WHERE payment_id = $1";

const PAYOUT: &str = "SELECT o.debit_request_id, o.merchant_id, o.owed, o.offset_kept, o.fee, \
       o.merchant_id = $2 AND o.sent = $3 AND o.currency = $4 AS as_asked, \
       EXISTS (SELECT 1 FROM payout_batch_input WHERE payment_id = o.payment_id) AS listed, \
       coalesce(o.provenance = 'LIVE' AND o.control_incarnation = $5 AND o.control_revision <= $6, false) \
         AS live_now, \
       EXISTS (SELECT 1 FROM payout_reservation WHERE payment_id = o.payment_id) \
         OR EXISTS (SELECT 1 FROM payout_evidence_hold WHERE payment_id = o.payment_id) AS granted, \
       EXISTS (SELECT 1 FROM ledger_entry \
               WHERE entry_key IN ('confirmed:' || o.entry_key, 'returned:' || o.entry_key)) \
         OR EXISTS (SELECT 1 FROM ledger_command \
                    WHERE scope = 'PAYOUT_CONFIRMATION' AND business_id = o.payment_id::text) AS settled, \
       EXISTS (SELECT 1 FROM bank_claim \
               WHERE kind = 'PAYOUT_PAID_TWICE' AND payment_id = o.payment_id::text) \
         AS claimed_as_paid_twice \
     FROM payout_obligation o WHERE o.payment_id = $1";

const ANYTHING_OF_THE_PAYOUT: &str = "SELECT EXISTS (SELECT 1 FROM payout_obligation WHERE payment_id = $1) \
       OR EXISTS (SELECT 1 FROM ledger_entry WHERE entry_key = $2) \
       OR EXISTS (SELECT 1 FROM ledger_command \
                  WHERE scope IN ('PAYOUT', 'PAYOUT_CONFIRMATION') AND business_id = $1::text) \
       OR EXISTS (SELECT 1 FROM payout_batch_input WHERE payment_id = $1) \
       OR EXISTS (SELECT 1 FROM payout_handover WHERE payment_id = $1) \
       OR EXISTS (SELECT 1 FROM payout_reservation WHERE payment_id = $1) \
       OR EXISTS (SELECT 1 FROM payout_evidence_hold WHERE payment_id = $1)";

const LIST: &str = "INSERT INTO payout_batch_input (payment_id, merchant_id, batch_order) \
     VALUES ($1, $2, nextval('payout_batch_order'))";

const KEEP: &str = "INSERT INTO payout_handover \
       (payment_id, merchant_id, sent, attempts, run_id, staff, reason_code, reason, reference, service) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING handed_over_at";

pub async fn hand_over(
    database: &Database,
    asked: &HandoverAsked,
) -> Result<HandoverAnswer, sqlx::Error> {
    let mut tx = begin(database).await?;
    let merchant = asked.merchant_id.to_string();
    let Some((control, gate)) = hold_for_a_batch(&mut tx, &merchant).await? else {
        return Ok(HandoverAnswer::ControlNotRead);
    };
    lock_the_order(&mut tx, asked.merchant_id).await?;
    lock_obligation(&mut tx, &Entry::payout_key(&asked.payment_id.to_string())).await?;
    let kept: Option<KeptHandover> = sqlx::query_as(KEPT)
        .bind(asked.payment_id)
        .fetch_optional(&mut *tx)
        .await?;
    let seen = HandoverSeen {
        before: match &kept {
            None => HandedOverBefore::Never,
            Some(kept) if kept.is(asked) => HandedOverBefore::AsAsked,
            Some(_) => HandedOverBefore::Otherwise,
        },
        single_grants_closed: single_grants_closed(&mut tx).await?,
        payouts_stopped: gate == PayoutGate::Blocked(PayoutBlockedBy::Block),
        payout: payout_read(&mut tx, asked, control).await?,
    };
    let answer = match (seen.judged(), kept) {
        (Handover::Kept, Some(kept)) => HandoverAnswer::HandedOver {
            run_id: kept.run_id,
            at: kept.handed_over_at,
        },
        (Handover::Kept, None) => return Err(sqlx::Error::RowNotFound),
        (Handover::Refused(why), _) => HandoverAnswer::Refused(why),
        (Handover::ToKeep, _) => HandoverAnswer::HandedOver {
            run_id: asked.run_id,
            at: keep(&mut tx, asked).await?,
        },
    };
    tx.commit().await?;
    Ok(answer)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordedForAPayout {
    pub nothing: bool,
    pub single_grants_closed: bool,
    pub payouts_stopped: bool,
}

pub async fn recorded_for(
    database: &Database,
    payment_id: i64,
    merchant_id: i64,
) -> Result<Option<RecordedForAPayout>, sqlx::Error> {
    let mut tx = begin(database).await?;
    let Some((_, gate)) = hold_for_a_batch(&mut tx, &merchant_id.to_string()).await? else {
        return Ok(None);
    };
    let single_grants_closed = single_grants_closed(&mut tx).await?;
    let something: bool = sqlx::query_scalar(ANYTHING_OF_THE_PAYOUT)
        .bind(payment_id)
        .bind(Entry::payout_key(&payment_id.to_string()))
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(RecordedForAPayout {
        nothing: !something,
        single_grants_closed,
        payouts_stopped: gate == PayoutGate::Blocked(PayoutBlockedBy::Block),
    }))
}

impl KeptHandover {
    fn is(&self, asked: &HandoverAsked) -> bool {
        self.run_id == asked.run_id
            && self.merchant_id == asked.merchant_id
            && self.sent == asked.sent
            && self.attempts == asked.attempts
    }
}

async fn single_grants_closed(tx: &mut PgConnection) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM single_payout_grant_closure)")
        .fetch_one(tx)
        .await
}

async fn payout_read(
    tx: &mut PgConnection,
    asked: &HandoverAsked,
    control: Control,
) -> Result<Option<PayoutToHandOver>, sqlx::Error> {
    let read: Option<PayoutRead> = sqlx::query_as(PAYOUT)
        .bind(asked.payment_id)
        .bind(asked.merchant_id)
        .bind(asked.sent)
        .bind(CURRENCY)
        .bind(control.incarnation)
        .bind(control.revision)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(read) = read else {
        return Ok(None);
    };
    let id = asked.payment_id.to_string();
    let command = Command::payout(
        Some(asked.service),
        &id,
        &read.debit_request_id,
        &read.merchant_id.to_string(),
        read.owed,
        read.offset_kept,
        read.fee,
    );
    let commands = commands_of(tx, &[(command, Entry::payout_key(&id))], RECORDED).await?;
    Ok(Some(PayoutToHandOver {
        as_asked: read.as_asked,
        listed: read.listed,
        live_now: read.live_now,
        command_as_a_batch_expects: commands.get(&id) == Some(&Kept::AsExpected),
        granted: read.granted,
        settled: read.settled,
        claimed_as_paid_twice: read.claimed_as_paid_twice,
    }))
}

async fn keep(tx: &mut PgConnection, asked: &HandoverAsked) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query(LIST)
        .bind(asked.payment_id)
        .bind(asked.merchant_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query_scalar(KEEP)
        .bind(asked.payment_id)
        .bind(asked.merchant_id)
        .bind(asked.sent)
        .bind(&asked.attempts)
        .bind(asked.run_id)
        .bind(&asked.staff)
        .bind(&asked.reason_code)
        .bind(&asked.reason)
        .bind(&asked.reference)
        .bind(asked.service)
        .fetch_one(tx)
        .await
}
