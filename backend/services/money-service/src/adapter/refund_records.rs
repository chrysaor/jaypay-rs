use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use sqlx::{FromRow, PgPool, types::Json};
use time::OffsetDateTime;

use super::{
    facts::PostedLine,
    payment_records::{CommandKept, EntryKept, MOST_SHOWN, commands_of, seen_at},
    persistence::{event_id_of_a_request, wallet_event},
    top_up_entries::{failed, snapshot_of},
};
use crate::{
    application::StoreFailed,
    domain::{Entry, PaymentRefund, WalletEvent, canonical_number, well_formed_number},
    ledger::{Command, Scope},
};

pub const REFUNDS_ASKED_AT_ONCE: usize = 200;
const REFUNDED_EVENT: &str = "wallet-refunded";
const RECORDED: &str = "RECORDED";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RefundAsked {
    pub payment_id: i64,
    pub refund_id: i64,
}

impl RefundAsked {
    pub fn named(payment_id: &str, refund_id: &str) -> Option<Self> {
        let number = |value: &str| {
            (well_formed_number(value) && canonical_number(value))
                .then(|| value.parse().ok())
                .flatten()
        };
        Some(Self {
            payment_id: number(payment_id)?,
            refund_id: number(refund_id)?,
        })
    }

    pub fn key(&self) -> String {
        format!(
            "{}{}",
            Entry::refunds_prefix(&self.payment_id.to_string()),
            self.refund_id
        )
    }

    fn debit_request_id(&self) -> String {
        Entry::debit_of_the_payment(&self.payment_id.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundDisagreement {
    RowOfAnotherRefund,
    NoEntry,
    NoRefundRow,
    DebitNotOfThePayment,
    EntryNotOfTheRefund,
    NoCommand,
    CommandOfAnotherResult,
    CommandOfOtherContent,
    NoEvent,
    EventNotOfTheRefund,
}

impl RefundDisagreement {
    pub fn name(self) -> &'static str {
        match self {
            Self::RowOfAnotherRefund => "ROW_OF_ANOTHER_REFUND",
            Self::NoEntry => "NO_ENTRY",
            Self::NoRefundRow => "NO_REFUND_ROW",
            Self::DebitNotOfThePayment => "DEBIT_NOT_OF_THE_PAYMENT",
            Self::EntryNotOfTheRefund => "ENTRY_NOT_OF_THE_REFUND",
            Self::NoCommand => "NO_COMMAND",
            Self::CommandOfAnotherResult => "COMMAND_OF_ANOTHER_RESULT",
            Self::CommandOfOtherContent => "COMMAND_OF_OTHER_CONTENT",
            Self::NoEvent => "NO_EVENT",
            Self::EventNotOfTheRefund => "EVENT_NOT_OF_THE_REFUND",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefundNoted {
    pub entry_key: String,
    pub refund: PaymentRefund,
    pub asked_after_payout: Option<bool>,
    pub recorded_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefundedEvent {
    pub member: String,
    pub debit_request_id: Option<String>,
    pub amount: Option<i64>,
    pub request_id: Option<String>,
    pub recorded_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefundEvidence {
    pub reason: RefundDisagreement,
    pub noted: Option<RefundNoted>,
    pub command: Option<CommandKept>,
    pub entry: Option<EntryKept>,
    pub event: Option<RefundedEvent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefundKept {
    Nothing,
    Refunded(Box<RefundNoted>),
    Disagrees(Box<RefundEvidence>),
}

impl RefundKept {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Nothing => "NOTHING",
            Self::Refunded(_) => "REFUNDED",
            Self::Disagrees(_) => "DISAGREES",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefundRecords {
    pub asked: RefundAsked,
    pub kept: RefundKept,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct PaymentTotal {
    pub payment_id: i64,
    pub debit_request_id: String,
    pub refund_count: i64,
    pub amount: i64,
    pub fee: i64,
    pub reversed_whole: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefundsRead {
    pub refunds: Vec<RefundRecords>,
    pub payments: Vec<PaymentTotal>,
    pub read_at: OffsetDateTime,
    pub watermark: String,
}

pub const RECORDS_OF: &str = "SELECT asked.payment_id, asked.refund_id, asked.entry_key, \
     noted.entry_key AS noted_key, noted.payment_id::text AS noted_payment, noted.refund_id::text AS noted_refund, \
     noted.debit_request_id, noted.payer_id::text AS payer, noted.merchant_id::text AS merchant, noted.amount, \
     noted.fee, noted.after_payout, noted.asked_after_payout, noted.recorded_at AS noted_at, \
     entry.recorded_at AS entry_recorded_at, \
     (SELECT count(*) FROM ledger_line line WHERE line.entry_key = asked.entry_key) AS line_count, \
     (SELECT coalesce(jsonb_agg(line), '[]'::jsonb) FROM ( \
         SELECT account_type AS \"accountType\", account_owner AS \"accountOwner\", currency, amount \
         FROM ledger_line WHERE entry_key = asked.entry_key ORDER BY line_id LIMIT $5) line) AS lines, \
     event.event_type, event.stream_id, event.payload, event.recorded_at AS event_recorded_at \
     FROM unnest($1::bigint[], $2::bigint[], $3::text[], $4::uuid[]) \
         AS asked (payment_id, refund_id, entry_key, event_id) \
     LEFT JOIN LATERAL ( \
         SELECT * FROM payment_refund refund WHERE refund.entry_key = asked.entry_key \
             OR (refund.payment_id = asked.payment_id AND refund.refund_id = asked.refund_id) \
         ORDER BY refund.entry_key <> asked.entry_key LIMIT 1) noted ON true \
     LEFT JOIN ledger_entry entry ON entry.entry_key = asked.entry_key \
     LEFT JOIN outlast_event event ON event.event_id = asked.event_id \
     ORDER BY asked.payment_id, asked.refund_id";

pub const TOTALS_OF: &str = "SELECT asked.payment_id, asked.debit_request_id, total.refund_count, \
     total.amount, total.fee, \
     EXISTS (SELECT 1 FROM wallet_change change WHERE change.refunded_request_id = asked.debit_request_id) \
         AS reversed_whole \
     FROM unnest($1::bigint[], $2::text[]) AS asked (payment_id, debit_request_id) \
     CROSS JOIN LATERAL ( \
         SELECT count(*) AS refund_count, \
         least(coalesce(sum(refund.amount), 0), 9223372036854775807)::bigint AS amount, \
         least(coalesce(sum(refund.fee), 0), 9223372036854775807)::bigint AS fee \
         FROM payment_refund refund WHERE refund.debit_request_id = asked.debit_request_id) total \
     ORDER BY asked.payment_id";

#[derive(FromRow)]
struct RecordRow {
    payment_id: i64,
    refund_id: i64,
    entry_key: String,
    noted_key: Option<String>,
    noted_payment: Option<String>,
    noted_refund: Option<String>,
    debit_request_id: Option<String>,
    payer: Option<String>,
    merchant: Option<String>,
    amount: Option<i64>,
    fee: Option<i64>,
    after_payout: Option<bool>,
    asked_after_payout: Option<bool>,
    noted_at: Option<OffsetDateTime>,
    entry_recorded_at: Option<OffsetDateTime>,
    line_count: i64,
    lines: Json<Vec<PostedLine>>,
    event_type: Option<String>,
    stream_id: Option<String>,
    payload: Option<Value>,
    event_recorded_at: Option<OffsetDateTime>,
}

impl RecordRow {
    fn noted(&mut self) -> Option<RefundNoted> {
        Some(RefundNoted {
            entry_key: self.noted_key.take()?,
            refund: PaymentRefund {
                payment_id: self.noted_payment.take()?,
                refund_id: self.noted_refund.take()?,
                debit_request_id: self.debit_request_id.take()?,
                payer_id: self.payer.take()?,
                merchant_id: self.merchant.take()?,
                amount: self.amount?,
                fee: self.fee?,
                after_payout: self.after_payout?,
            },
            asked_after_payout: self.asked_after_payout,
            recorded_at: self.noted_at?,
        })
    }

    fn entry(&mut self) -> Option<EntryKept> {
        Some(EntryKept {
            recorded_at: self.entry_recorded_at?,
            lines: std::mem::take(&mut self.lines.0),
            line_count: self.line_count,
        })
    }

    fn event(&mut self) -> Option<RefundedEvent> {
        let (event_type, payload) = (self.event_type.take()?, self.payload.take()?);
        let (request_id, debit_request_id, amount) = match wallet_event(&event_type, &payload) {
            Some(WalletEvent::Refunded {
                request_id,
                refunded_request_id,
                amount,
            }) => (Some(request_id), Some(refunded_request_id), Some(amount)),
            _ => (None, None, None),
        };
        Some(RefundedEvent {
            member: self.stream_id.take()?,
            debit_request_id,
            amount,
            recorded_at: self.event_recorded_at?,
            request_id,
        })
    }
}

struct Records {
    asked: RefundAsked,
    entry_key: String,
    noted: Option<RefundNoted>,
    command: Option<CommandKept>,
    entry: Option<EntryKept>,
    event: Option<RefundedEvent>,
}

impl Records {
    fn of(mut row: RecordRow, commands: &mut BTreeMap<String, CommandKept>) -> Self {
        Self {
            asked: RefundAsked {
                payment_id: row.payment_id,
                refund_id: row.refund_id,
            },
            noted: row.noted(),
            command: commands.remove(&row.entry_key),
            entry: row.entry(),
            event: row.event(),
            entry_key: row.entry_key,
        }
    }

    fn is_empty(&self) -> bool {
        self.noted.is_none()
            && self.command.is_none()
            && self.entry.is_none()
            && self.event.is_none()
    }

    fn kept(self) -> RefundKept {
        if self.is_empty() {
            return RefundKept::Nothing;
        }
        match self.agreed() {
            Ok(noted) => RefundKept::Refunded(Box::new(noted.clone())),
            Err(reason) => RefundKept::Disagrees(Box::new(RefundEvidence {
                reason,
                noted: self.noted,
                command: self.command,
                entry: self.entry,
                event: self.event,
            })),
        }
    }

    fn agreed(&self) -> Result<&RefundNoted, RefundDisagreement> {
        if self.noted.as_ref().is_some_and(|noted| {
            noted.entry_key != self.entry_key || noted.refund.key() != self.entry_key
        }) {
            return Err(RefundDisagreement::RowOfAnotherRefund);
        }
        let entry = self.entry.as_ref().ok_or(RefundDisagreement::NoEntry)?;
        let noted = self.noted.as_ref().ok_or(RefundDisagreement::NoRefundRow)?;
        let refund = &noted.refund;
        if refund.debit_request_id != self.asked.debit_request_id() {
            return Err(RefundDisagreement::DebitNotOfThePayment);
        }
        if !entry.is(&Entry::refund(refund)) {
            return Err(RefundDisagreement::EntryNotOfTheRefund);
        }
        let command = self.command.as_ref().ok_or(RefundDisagreement::NoCommand)?;
        if command.result != RECORDED || !command.posted(&[&self.entry_key]) {
            return Err(RefundDisagreement::CommandOfAnotherResult);
        }
        if !command.records(&Command::payment_refund(None, refund)) {
            return Err(RefundDisagreement::CommandOfOtherContent);
        }
        let event = self.event.as_ref().ok_or(RefundDisagreement::NoEvent)?;
        if event.member != refund.payer_id
            || event.amount != Some(refund.amount)
            || event.debit_request_id.as_ref() != Some(&refund.debit_request_id)
            || event.request_id.as_ref() != Some(&self.entry_key)
        {
            return Err(RefundDisagreement::EventNotOfTheRefund);
        }
        Ok(noted)
    }
}

pub async fn records_of(
    pool: &PgPool,
    asked: &BTreeSet<RefundAsked>,
) -> Result<RefundsRead, StoreFailed> {
    let payment_ids: Vec<i64> = asked.iter().map(|refund| refund.payment_id).collect();
    let refund_ids: Vec<i64> = asked.iter().map(|refund| refund.refund_id).collect();
    let keys: Vec<String> = asked.iter().map(RefundAsked::key).collect();
    let events: Vec<_> = keys
        .iter()
        .map(|key| event_id_of_a_request(REFUNDED_EVENT, key))
        .collect();
    let (payments, debits): (Vec<i64>, Vec<String>) = asked
        .iter()
        .map(|refund| (refund.payment_id, refund.debit_request_id()))
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .unzip();
    let mut snapshot = snapshot_of(pool).await?;
    let (read_at, watermark) = seen_at(&mut snapshot).await?;
    let rows: Vec<RecordRow> = sqlx::query_as(RECORDS_OF)
        .bind(&payment_ids)
        .bind(&refund_ids)
        .bind(&keys)
        .bind(&events)
        .bind(MOST_SHOWN)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    let mut commands: BTreeMap<String, CommandKept> =
        commands_of(&mut snapshot, &keys, &[Scope::PaymentRefund.name()])
            .await?
            .into_iter()
            .map(|command| (command.business_id.clone(), command))
            .collect();
    let payments: Vec<PaymentTotal> = sqlx::query_as(TOTALS_OF)
        .bind(&payments)
        .bind(&debits)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    snapshot.commit().await.map_err(failed)?;
    Ok(RefundsRead {
        refunds: rows
            .into_iter()
            .map(|row| Records::of(row, &mut commands))
            .map(|records| RefundRecords {
                asked: records.asked,
                kept: records.kept(),
            })
            .collect(),
        payments,
        read_at,
        watermark,
    })
}
