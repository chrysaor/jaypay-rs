use jaypay_common::{database::Database, paging::KeyPage};
use sqlx::FromRow;
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use super::payout_batch::{Held, Work, recheck::is_known};
use crate::domain::{
    CURRENCY,
    payout_batch::attempt_key,
    payout_progress::{Closed, Reached, StatementMatch},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Every,
    Stuck,
}

#[derive(Clone, Debug, FromRow)]
pub struct Progress {
    pub batch_id: Uuid,
    pub merchant_id: i64,
    pub payout_day: Date,
    pub of_payments: i64,
    pub of_amount: i64,
    pub drafted_payments: i64,
    pub drafted_amount: i64,
    pub queued_at: OffsetDateTime,
    pub served_at: OffsetDateTime,
    pub sealed_at: Option<OffsetDateTime>,
    pub dropped_at: Option<OffsetDateTime>,
    pub dropped_because: Option<String>,
    pub emptied_at: Option<OffsetDateTime>,
    pub stopped_at: Option<OffsetDateTime>,
    pub stopped_because: Option<String>,
    pub stopped_at_payment: Option<i64>,
    pub made_at: Option<OffsetDateTime>,
    pub closed_at: Option<OffsetDateTime>,
    pub closed_as: Option<String>,
    pub of_the_account: Option<bool>,
    pub granted_at: Option<OffsetDateTime>,
    pub transaction_number: Option<i64>,
    pub return_number: Option<i64>,
    pub returned_at: Option<OffsetDateTime>,
    pub return_request_id: Option<String>,
    pub taken_again: bool,
    pub merchant_waits_for: Option<String>,
    #[sqlx(json(nullable))]
    pub held: Option<Held>,
    #[sqlx(json)]
    pub work: Vec<Work>,
}

impl Progress {
    pub fn reached(&self) -> Reached {
        Reached {
            queued_at: self.queued_at,
            stopped_at: self.stopped_at,
            dropped_at: self.dropped_at,
            made_at: self.made_at,
            granted_at: self.granted_at,
            closed: self
                .closed_as
                .as_deref()
                .and_then(Closed::named)
                .zip(self.closed_at),
            confirmed_at: self
                .work
                .iter()
                .find(|work| work.kind == "CONFIRMATION")
                .and_then(|work| work.done_at),
            returned_at: self.returned_at,
            taken_again: self.taken_again,
            held_at: self.held.as_ref().map(|held| held.since),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnTheStatement {
    pub step: &'static str,
    pub state: StatementMatch,
    pub day: Option<Date>,
}

#[derive(Clone, Debug, FromRow)]
pub struct PaymentProgress {
    pub payment_id: i64,
    pub sent: i64,
    pub state: String,
}

macro_rules! taken_again {
    ($batch:literal) => {
        concat!(
            "NOT EXISTS (SELECT 1 FROM payout_batch_item sent WHERE sent.batch_id = ",
            $batch,
            " AND NOT EXISTS (SELECT 1 FROM payout_batch_item later \
               LEFT JOIN payout_batch left_again ON left_again.batch_id = later.batch_id \
               WHERE later.payment_id = sent.payment_id AND later.batch_id > sent.batch_id \
                 AND (later.released_at IS NULL OR left_again.closed_as = 'MOVED')))"
        )
    };
}

macro_rules! progress_of {
    ($listed:expr) => {
        concat!(
            "SELECT draft.batch_id, draft.merchant_id, draft.payout_day, draft.of_payments, draft.of_amount, \
               draft.payments AS drafted_payments, draft.amount AS drafted_amount, draft.queued_at, \
               draft.served_at, draft.sealed_at, draft.dropped_at, draft.dropped_because, draft.emptied_at, \
               draft.stopped_at, draft.stopped_because, draft.stopped_at_payment, \
               batch.made_at, batch.closed_at, batch.closed_as, batch.of_the_account, \
               reserved.recorded_at AS granted_at, outcome.transaction_number, \
               returned.transaction_number AS return_number, returned.recorded_at AS returned_at, \
               returned.return_request_id, \
               returned.batch_id IS NOT NULL AND ", taken_again!("draft.batch_id"), " AS taken_again, \
               (SELECT wait.reason FROM payout_batch_wait wait \
                WHERE wait.merchant_id = draft.merchant_id) AS merchant_waits_for, \
               CASE WHEN hold.batch_id IS NOT NULL THEN jsonb_build_object('since', hold.recorded_at, \
                 'number', hold.hold_number, 'because', hold.held_because, 'told_kind', hold.told_kind, \
                 'told_number', hold.told_number) END AS held, \
               (SELECT coalesce(jsonb_agg(work ORDER BY work.queued_at, work.kind), '[]') \
                FROM payout_batch_work work WHERE work.batch_id = draft.batch_id) AS work \
             FROM payout_batch_draft draft \
             LEFT JOIN payout_batch batch ON batch.batch_id = draft.batch_id \
             LEFT JOIN payout_batch_reservation reserved ON reserved.batch_id = draft.batch_id \
             LEFT JOIN payout_batch_evidence outcome ON outcome.batch_id = draft.batch_id \
               AND outcome.kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION') \
             LEFT JOIN LATERAL (SELECT * FROM payout_batch_evidence told \
               WHERE told.batch_id = draft.batch_id AND told.kind = 'RETURN' LIMIT 1) returned ON true \
             LEFT JOIN LATERAL (SELECT * FROM payout_batch_evidence told \
               WHERE told.batch_id = draft.batch_id AND told.kind = 'HOLD' AND told.ended_at IS NULL \
               ORDER BY told.hold_number LIMIT 1) hold ON true \
             WHERE draft.batch_id = ANY(ARRAY(",
            $listed,
            ")) ORDER BY draft.batch_id DESC"
        )
    };
}

pub const EVERY: &str = progress_of!(
    "SELECT batch_id FROM payout_batch_draft WHERE emptied_at IS NULL AND batch_id < $1 \
     ORDER BY batch_id DESC LIMIT $2"
);

pub const STUCK: &str = progress_of!(concat!(
    "(SELECT DISTINCT batch_id FROM payout_batch_evidence WHERE kind = 'HOLD' AND ended_at IS NULL AND batch_id < $1 \
        ORDER BY batch_id DESC LIMIT $2) \
     UNION (SELECT told.batch_id FROM payout_batch_evidence told WHERE told.kind = 'RETURN' AND told.batch_id < $1 \
        AND NOT ",
    taken_again!("told.batch_id"),
    " \
        ORDER BY told.batch_id DESC LIMIT $2) \
     UNION (SELECT batch_id FROM payout_batch_draft WHERE stopped_at IS NOT NULL AND batch_id < $1 \
        ORDER BY batch_id DESC LIMIT $2) \
     ORDER BY batch_id DESC LIMIT $2"
));

const ONE: &str = progress_of!("SELECT $1::uuid");

pub const ON_THE_STATEMENT: &str = "SELECT allocated.statement_day, entry.state AS entry, \
       line.state AS line, line.detail AS line_detail \
     FROM cash_genesis genesis \
     LEFT JOIN cash_allocation allocated ON allocated.account = genesis.account \
       AND allocated.currency = genesis.currency AND allocated.request_id = $2 \
     LEFT JOIN LATERAL (SELECT state FROM cash_item WHERE account = genesis.account \
       AND currency = genesis.currency AND side = 'LEDGER' AND request_id = $2 AND closed_at IS NULL \
       ORDER BY item_id LIMIT 1) entry ON true \
     LEFT JOIN LATERAL (SELECT state, detail FROM cash_item WHERE account = genesis.account \
       AND currency = genesis.currency AND side = 'BANK' AND closed_at IS NULL \
       AND (request_id = $2 OR transaction_number = ANY(ARRAY(SELECT transaction_number FROM cash_allocation_bank \
         WHERE account = genesis.account AND currency = genesis.currency AND request_id = $2))) \
       ORDER BY coalesce(detail LIKE 'ALLOCATED_LINE_%', false) DESC, item_id LIMIT 1) line ON true \
     WHERE genesis.currency = $1";

pub const PAYMENTS: &str = "SELECT item.payment_id, item.sent, \
       CASE WHEN item.payment_id <= reversal.through_payment_id THEN 'RETURNED' \
            WHEN item.released_at IS NOT NULL THEN 'RELEASED' \
            WHEN item.payment_id <= confirmation.through_payment_id THEN 'CONFIRMED' \
            ELSE 'WAITING' END AS state \
     FROM payout_batch_item item \
     LEFT JOIN payout_batch_work confirmation \
       ON confirmation.batch_id = item.batch_id AND confirmation.kind = 'CONFIRMATION' \
     LEFT JOIN payout_batch_work reversal \
       ON reversal.batch_id = item.batch_id AND reversal.kind = 'REVERSAL' \
     WHERE item.batch_id = $1 AND item.payment_id > $2 ORDER BY item.payment_id LIMIT $3";

pub async fn listed(
    database: &Database,
    which: Which,
    page: &KeyPage<Uuid>,
) -> Result<Vec<Progress>, sqlx::Error> {
    sqlx::query_as(match which {
        Which::Every => EVERY,
        Which::Stuck => STUCK,
    })
    .bind(page.after.unwrap_or(Uuid::max()))
    .bind(page.one_more())
    .fetch_all(database.pool())
    .await
}

pub async fn one(
    database: &Database,
    batch_id: Uuid,
) -> Result<Option<(Progress, Option<Vec<OnTheStatement>>)>, sqlx::Error> {
    let Some(progress): Option<Progress> = sqlx::query_as(ONE)
        .bind(batch_id)
        .fetch_optional(database.pool())
        .await?
    else {
        return Ok(None);
    };
    let mut steps = Vec::new();
    let named = [
        ("MOVEMENT", Some(attempt_key(batch_id))),
        ("RETURN", progress.return_request_id.clone()),
    ];
    for (step, request_id) in named {
        let Some(request_id) = request_id else {
            continue;
        };
        let Some(seen) = on_the_statement(database, step, &request_id).await? else {
            return Ok(Some((progress, None)));
        };
        steps.push(seen);
    }
    Ok(Some((progress, Some(steps))))
}

#[derive(FromRow)]
struct Seen {
    statement_day: Option<Date>,
    entry: Option<String>,
    line: Option<String>,
    line_detail: Option<String>,
}

async fn on_the_statement(
    database: &Database,
    step: &'static str,
    request_id: &str,
) -> Result<Option<OnTheStatement>, sqlx::Error> {
    let seen: Option<Seen> = sqlx::query_as(ON_THE_STATEMENT)
        .bind(CURRENCY)
        .bind(request_id)
        .fetch_optional(database.pool())
        .await?;
    Ok(seen.map(|seen| OnTheStatement {
        step,
        state: StatementMatch::of(
            seen.statement_day.is_some(),
            seen.entry.as_deref(),
            seen.line
                .as_deref()
                .map(|state| (state, seen.line_detail.as_deref())),
        ),
        day: seen.statement_day,
    }))
}

pub async fn payments(
    database: &Database,
    batch_id: Uuid,
    page: &KeyPage<i64>,
) -> Result<Option<Vec<PaymentProgress>>, sqlx::Error> {
    let found: Vec<PaymentProgress> = sqlx::query_as(PAYMENTS)
        .bind(batch_id)
        .bind(page.after.unwrap_or(0))
        .bind(page.one_more())
        .fetch_all(database.pool())
        .await?;
    if !found.is_empty() {
        return Ok(Some(found));
    }
    Ok(is_known(database, batch_id).await?.then_some(found))
}
