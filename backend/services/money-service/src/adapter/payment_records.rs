use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, PgConnection, PgPool, types::Json};
use time::OffsetDateTime;

use super::{
    facts::PostedLine,
    payout_records::{PayoutRecords, payouts_of},
    persistence::{event_id_of_a_request, wallet_event},
    top_up_entries::{failed, snapshot_of},
};
use crate::{
    application::StoreFailed,
    domain::{AccountType, CURRENCY, ChangeStatus, ChangeType, Entry, Payee, Voiding, WalletEvent},
    ledger::{Command, Operation, Recorded, Scope},
};

const PAID_EVENT: &str = "wallet-paid";
pub(super) const MOST_SHOWN: i64 = 4;
const LONGEST_KEY_SHOWN: i32 = 255;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    Nothing,
    Debited {
        payer: String,
        merchant: String,
        price: i64,
        fee: i64,
    },
    Failed {
        payer: String,
        price: i64,
    },
    Voided {
        payer: String,
        price: i64,
    },
    Disagrees(Box<Evidence>),
}

impl Kept {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Nothing => "NOTHING",
            Self::Debited { .. } => "DEBITED",
            Self::Failed { .. } => "FAILED",
            Self::Voided { .. } => "VOIDED",
            Self::Disagrees(_) => "DISAGREES",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Disagreement {
    AnotherFlow,
    NoWalletChange,
    WalletChangeNotOfADebit,
    NoCommand,
    CommandOfAnotherResult,
    CommandOfOtherContent,
    NoEntry,
    EntryNotExpected,
    EntryNotOfThePayment,
    NoEvent,
    EventNotOfThePayment,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeShown {
    pub change_type: String,
    pub status: String,
    pub member: Option<String>,
    pub amount: Option<i64>,
    pub requested_at: OffsetDateTime,
}

struct ChangeKept {
    change_type: String,
    status: String,
    member: String,
    amount: i64,
    requested_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct CommandKept {
    pub(super) business_id: String,
    pub scope: String,
    pub operation: String,
    pub caller: Option<String>,
    pub result: String,
    pub entry_keys: Vec<Option<String>>,
    pub entry_key_count: i64,
    pub recorded_at: OffsetDateTime,
    fingerprint: String,
    fingerprint_version: i16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryKept {
    pub recorded_at: OffsetDateTime,
    pub lines: Vec<PostedLine>,
    pub line_count: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventKept {
    pub member: String,
    pub merchant: Option<String>,
    pub amount: Option<i64>,
    pub recorded_at: OffsetDateTime,
    request_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub reason: Disagreement,
    pub change: Option<ChangeShown>,
    pub commands: Vec<CommandKept>,
    pub entry: Option<EntryKept>,
    pub event: Option<EventKept>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaymentRecords {
    pub debit_request_id: String,
    pub kept: Kept,
    pub payout: Option<PayoutRecords>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordsRead {
    pub payments: Vec<PaymentRecords>,
    pub read_at: OffsetDateTime,
    pub watermark: String,
}

const RECORDS_OF: &str = "SELECT asked.debit_request_id, \
     change.change_type, change.status, change.membership_id::text AS member, change.amount, change.requested_at, \
     entry.recorded_at AS entry_recorded_at, \
     (SELECT count(*) FROM ledger_line line WHERE line.entry_key = asked.debit_request_id) AS line_count, \
     (SELECT coalesce(jsonb_agg(line), '[]'::jsonb) FROM ( \
         SELECT account_type AS \"accountType\", account_owner AS \"accountOwner\", currency, amount \
         FROM ledger_line WHERE entry_key = asked.debit_request_id ORDER BY line_id LIMIT $3) line) AS lines, \
     event.event_type, event.stream_id, event.payload, event.recorded_at AS event_recorded_at \
     FROM unnest($1::text[], $2::uuid[]) AS asked (debit_request_id, event_id) \
     LEFT JOIN wallet_change change ON change.request_id = asked.debit_request_id \
     LEFT JOIN ledger_entry entry ON entry.entry_key = asked.debit_request_id \
     LEFT JOIN outlast_event event ON event.event_id = asked.event_id \
     ORDER BY asked.debit_request_id";

pub const COMMANDS_OF: &str = "SELECT command.business_id, command.scope, command.operation, command.caller, \
     command.result, command.fingerprint, command.fingerprint_version, command.recorded_at, \
     ARRAY(SELECT left(key, $4) FROM unnest(command.entry_keys[1:$3]) AS key) AS entry_keys, \
     cardinality(command.entry_keys)::bigint AS entry_key_count \
     FROM unnest($1::text[]) AS asked (business_id) \
     JOIN ledger_command command ON command.scope = ANY($2) AND command.business_id = asked.business_id";

#[derive(FromRow)]
struct RecordRow {
    debit_request_id: String,
    change_type: Option<String>,
    status: Option<String>,
    member: Option<String>,
    amount: Option<i64>,
    requested_at: Option<OffsetDateTime>,
    entry_recorded_at: Option<OffsetDateTime>,
    line_count: i64,
    lines: Json<Vec<PostedLine>>,
    event_type: Option<String>,
    stream_id: Option<String>,
    payload: Option<Value>,
    event_recorded_at: Option<OffsetDateTime>,
}

struct Records {
    debit_request_id: String,
    change: Option<ChangeKept>,
    command: Option<CommandKept>,
    reversal: Option<CommandKept>,
    entry: Option<EntryKept>,
    event: Option<EventKept>,
}

impl RecordRow {
    fn change(&mut self) -> Option<ChangeKept> {
        Some(ChangeKept {
            change_type: self.change_type.take()?,
            status: self.status.take()?,
            member: self.member.take()?,
            amount: self.amount?,
            requested_at: self.requested_at?,
        })
    }

    fn entry(&mut self) -> Option<EntryKept> {
        Some(EntryKept {
            recorded_at: self.entry_recorded_at?,
            lines: std::mem::take(&mut self.lines.0),
            line_count: self.line_count,
        })
    }

    fn event(&mut self) -> Option<EventKept> {
        let (event_type, payload) = (self.event_type.take()?, self.payload.take()?);
        let (request_id, merchant, amount) = match wallet_event(&event_type, &payload) {
            Some(WalletEvent::Paid {
                request_id,
                merchant_id,
                amount,
            }) => (Some(request_id), Some(merchant_id), Some(amount)),
            _ => (None, None, None),
        };
        Some(EventKept {
            member: self.stream_id.take()?,
            merchant,
            amount,
            recorded_at: self.event_recorded_at?,
            request_id,
        })
    }
}

impl Records {
    fn of(mut row: RecordRow, commands: &mut BTreeMap<(String, String), CommandKept>) -> Self {
        let mut command = |scope: Scope| {
            commands.remove(&(row.debit_request_id.clone(), scope.name().to_owned()))
        };
        Self {
            command: command(Scope::Change),
            reversal: command(Scope::Reversal),
            change: row.change(),
            entry: row.entry(),
            event: row.event(),
            debit_request_id: row.debit_request_id,
        }
    }
}

impl ChangeKept {
    fn shown(self, of_a_payment: bool) -> ChangeShown {
        ChangeShown {
            change_type: self.change_type,
            status: self.status,
            member: of_a_payment.then_some(self.member),
            amount: of_a_payment.then_some(self.amount),
            requested_at: self.requested_at,
        }
    }
}

impl CommandKept {
    pub(super) fn records(&self, command: &Command) -> bool {
        self.operation == command.operation().name()
            && command.is(&Recorded {
                fingerprint: self.fingerprint.clone(),
                fingerprint_version: self.fingerprint_version,
                result: self.result.clone(),
            }) == Some(true)
    }

    pub(super) fn posted(&self, entry_keys: &[&str]) -> bool {
        usize::try_from(self.entry_key_count) == Ok(entry_keys.len())
            && self
                .entry_keys
                .iter()
                .map(Option::as_deref)
                .eq(entry_keys.iter().copied().map(Some))
    }

    fn of_another(&self, caller: &str) -> bool {
        self.caller.as_deref().is_some_and(|named| named != caller)
    }
}

impl EntryKept {
    fn pays_a_merchant(&self) -> bool {
        [AccountType::MerchantPayables, AccountType::FeeRevenue]
            .iter()
            .any(|kind| {
                self.lines
                    .iter()
                    .any(|line| line.account_type == kind.name())
            })
    }

    fn shown(mut self, of_a_payment: bool) -> Self {
        if !of_a_payment {
            self.lines.clear();
        }
        self
    }

    fn payee(&self) -> Option<(Option<String>, i64)> {
        let (mut merchant, mut fee) = (None, 0);
        for line in &self.lines {
            if line.account_type == AccountType::MerchantPayables.name() {
                merchant = Some(line.account_owner.clone());
            } else if line.account_type == AccountType::FeeRevenue.name() {
                fee = line.amount.checked_neg()?;
            }
        }
        Some((merchant, fee))
    }

    pub(super) fn is(&self, expected: &Entry) -> bool {
        usize::try_from(self.line_count) == Ok(expected.lines().len())
            && expected.lines().iter().all(|expected| {
                self.lines.iter().any(|line| {
                    line.account_type == expected.account.kind.name()
                        && line.account_owner == expected.account.owner
                        && line.currency == CURRENCY
                        && line.amount == expected.amount
                })
            })
    }
}

impl Records {
    fn is_empty(&self) -> bool {
        self.change.is_none()
            && self.command.is_none()
            && self.reversal.is_none()
            && self.entry.is_none()
            && self.event.is_none()
    }

    fn of_another_flow(&self, caller: &str) -> bool {
        match (&self.command, &self.reversal, &self.change) {
            (Some(command), _, _) => {
                command.operation != Operation::Payment.name() || command.of_another(caller)
            }
            (None, Some(reversal), _) if reversal.of_another(caller) => true,
            (None, _, Some(change)) => change.change_type == ChangeType::Increase.name(),
            _ => false,
        }
    }

    fn of_a_payment(&self, caller: &str) -> bool {
        self.command.is_some()
            || self.event.is_some()
            || self
                .reversal
                .as_ref()
                .is_some_and(|reversal| reversal.caller.as_deref() == Some(caller))
            || self.entry.as_ref().is_some_and(EntryKept::pays_a_merchant)
    }

    fn kept(self, caller: &str) -> Kept {
        if self.is_empty() {
            return Kept::Nothing;
        }
        if self.of_another_flow(caller) {
            return Kept::Disagrees(Box::new(Evidence {
                reason: Disagreement::AnotherFlow,
                change: None,
                commands: self.command.into_iter().chain(self.reversal).collect(),
                entry: None,
                event: None,
            }));
        }
        let of_a_payment = self.of_a_payment(caller);
        match self.agreed() {
            Ok(kept) => kept,
            Err(reason) => Kept::Disagrees(Box::new(Evidence {
                reason,
                change: self.change.map(|change| change.shown(of_a_payment)),
                commands: self.command.into_iter().chain(self.reversal).collect(),
                entry: self.entry.map(|entry| entry.shown(of_a_payment)),
                event: self.event,
            })),
        }
    }

    fn agreed(&self) -> Result<Kept, Disagreement> {
        let change = self.change.as_ref().ok_or(Disagreement::NoWalletChange)?;
        let ended = match ChangeStatus::named(&change.status) {
            Some(
                ended @ (ChangeStatus::Succeeded | ChangeStatus::Failed | ChangeStatus::Voided),
            ) if change.change_type == ChangeType::Decrease.name() && change.amount > 0 => ended,
            _ => return Err(Disagreement::WalletChangeNotOfADebit),
        };
        let ends_it = match ended {
            ChangeStatus::Voided => &self.reversal,
            _ => &self.command,
        }
        .as_ref()
        .ok_or(Disagreement::NoCommand)?;
        self.reversal_agrees(change, ended)?;
        let entry_keys: &[&str] = match ended {
            ChangeStatus::Succeeded => &[&self.debit_request_id],
            _ => &[],
        };
        if let Some(command) = &self.command
            && (ended == ChangeStatus::Voided
                || command.result != ended.name()
                || !command.posted(entry_keys))
        {
            return Err(Disagreement::CommandOfAnotherResult);
        }
        let (payer, price) = (change.member.clone(), change.amount);
        match ended {
            ChangeStatus::Succeeded => self.debited(ends_it, payer, price),
            _ if self.entry.is_some() => Err(Disagreement::EntryNotExpected),
            _ if self.event.is_some() => Err(Disagreement::EventNotOfThePayment),
            ChangeStatus::Voided => Ok(Kept::Voided { payer, price }),
            _ => Ok(Kept::Failed { payer, price }),
        }
    }

    fn reversal_agrees(
        &self,
        change: &ChangeKept,
        ended: ChangeStatus,
    ) -> Result<(), Disagreement> {
        let Some(reversal) = &self.reversal else {
            return Ok(());
        };
        let command = Command::reversal(
            None,
            ChangeType::Decrease,
            &self.debit_request_id,
            &change.member,
            change.amount,
        );
        if !reversal.records(&command) {
            Err(Disagreement::CommandOfOtherContent)
        } else if reversal.result != Voiding::of(ended).name() || !reversal.posted(&[]) {
            Err(Disagreement::CommandOfAnotherResult)
        } else {
            Ok(())
        }
    }

    fn debited(
        &self,
        command: &CommandKept,
        payer: String,
        price: i64,
    ) -> Result<Kept, Disagreement> {
        let entry = self.entry.as_ref().ok_or(Disagreement::NoEntry)?;
        let (credited, fee) = entry.payee().ok_or(Disagreement::EntryNotOfThePayment)?;
        if !(0..=price).contains(&fee) {
            return Err(Disagreement::EntryNotOfThePayment);
        }
        let event = self.event.as_ref().ok_or(Disagreement::NoEvent)?;
        let told = event
            .merchant
            .clone()
            .ok_or(Disagreement::EventNotOfThePayment)?;
        let merchant = credited.unwrap_or_else(|| told.clone());
        let to = |merchant: &str| Payee {
            merchant_id: merchant.to_owned(),
            fee,
        };
        let id = &self.debit_request_id;
        if !entry.is(&Entry::payment(id, &payer, price, &to(&merchant))) {
            return Err(Disagreement::EntryNotOfThePayment);
        }
        if event.member != payer
            || event.amount != Some(price)
            || event.request_id.as_ref() != Some(id)
        {
            return Err(Disagreement::EventNotOfThePayment);
        }
        let named = command.records(&Command::payment(None, id, &payer, price, &to(&told)));
        match (merchant == told, named) {
            (true, true) => Ok(Kept::Debited {
                payer,
                merchant,
                price,
                fee,
            }),
            (true, false) => Err(Disagreement::CommandOfOtherContent),
            (false, true) => Err(Disagreement::EntryNotOfThePayment),
            (false, false) => Err(Disagreement::EventNotOfThePayment),
        }
    }
}

pub(super) async fn seen_at(
    snapshot: &mut PgConnection,
) -> Result<(OffsetDateTime, String), StoreFailed> {
    sqlx::query_as("SELECT statement_timestamp(), pg_snapshot_xmin(pg_current_snapshot())::text")
        .fetch_one(snapshot)
        .await
        .map_err(failed)
}

pub(super) async fn commands_of(
    snapshot: &mut PgConnection,
    business_ids: &[String],
    scopes: &[&str],
) -> Result<Vec<CommandKept>, StoreFailed> {
    sqlx::query_as(COMMANDS_OF)
        .bind(business_ids)
        .bind(scopes)
        .bind(MOST_SHOWN)
        .bind(LONGEST_KEY_SHOWN)
        .fetch_all(snapshot)
        .await
        .map_err(failed)
}

pub async fn records_of(
    pool: &PgPool,
    caller: &str,
    debit_request_ids: &[String],
) -> Result<RecordsRead, StoreFailed> {
    let events: Vec<_> = debit_request_ids
        .iter()
        .map(|id| event_id_of_a_request(PAID_EVENT, id))
        .collect();
    let mut snapshot = snapshot_of(pool).await?;
    let (read_at, watermark) = seen_at(&mut snapshot).await?;
    let rows: Vec<RecordRow> = sqlx::query_as(RECORDS_OF)
        .bind(debit_request_ids)
        .bind(&events)
        .bind(MOST_SHOWN)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    let commands = commands_of(
        &mut snapshot,
        debit_request_ids,
        &[Scope::Change.name(), Scope::Reversal.name()],
    )
    .await?;
    let payment_ids: Vec<&str> = debit_request_ids
        .iter()
        .filter_map(|id| Entry::payment_of_the_debit(id))
        .collect();
    let mut payouts = payouts_of(&mut snapshot, &payment_ids).await?;
    snapshot.commit().await.map_err(failed)?;
    let mut commands: BTreeMap<(String, String), CommandKept> = commands
        .into_iter()
        .map(|command| {
            (
                (command.business_id.clone(), command.scope.clone()),
                command,
            )
        })
        .collect();
    Ok(RecordsRead {
        payments: rows
            .into_iter()
            .map(|row| Records::of(row, &mut commands))
            .map(|records| PaymentRecords {
                payout: Entry::payment_of_the_debit(&records.debit_request_id)
                    .and_then(|payment_id| payouts.remove(payment_id)),
                debit_request_id: records.debit_request_id.clone(),
                kept: records.kept(caller),
            })
            .collect(),
        read_at,
        watermark,
    })
}
