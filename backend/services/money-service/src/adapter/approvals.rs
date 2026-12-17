use std::sync::Arc;

use jaypay_common::paging::{Mark, MarkId};
use jaypay_common::{
    approval::{AloneToday, Tiers},
    approval_book::{
        AloneAction, AloneBook, ApprovalRequest, Approvals, CarriedOut, CarryOut, carried_out_in,
    },
    staff::StaffReason,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use tracing::{info, warn};

use crate::{
    Money,
    application::{Books, ReviewFailed},
    domain::{Account, AccountType, Entry, Line, Reason, ReasonCode, Resolution},
    ledger::{Command, staff_named},
};

pub const SERVICE: &str = "money-service";
pub const LEDGER_ADJUSTMENT: &str = "LEDGER_ADJUSTMENT";
pub const RESOLVE_REVIEW: &str = "RESOLVE_RECHARGE_REVIEW";
pub const SETTLE_DIRECT_TOP_UP: &str = "SETTLE_DIRECT_TOP_UP";
const MOST_OPEN_ITEMS: i64 = 200;
const LONGEST_INCIDENT: usize = 200;
const MOST_LINES: usize = 20;

pub struct MoneyCarry {
    pub money: Arc<Money>,
    pub pool: PgPool,
    #[cfg(feature = "failpoints")]
    pub failpoints: Arc<crate::failpoints::FailPointRegistry>,
}

pub const TOP_UPS_RETIRED: &str = "TOP_UPS_RETIRED";

pub struct StaffActions {
    pub money: Arc<Money>,
    pub approvals: Arc<Approvals<MoneyCarry>>,
    pub tiers: Tiers,
    pub alone: PgAloneBook,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdjustmentLine {
    pub account_type: String,
    #[serde(default)]
    pub account_owner: String,
    pub amount: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adjustment {
    pub lines: Vec<AdjustmentLine>,
    pub incident: String,
    pub amount: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Adjusted {
    pub adjustment_id: i64,
    pub entry_key: String,
    pub amount: i64,
    pub incident: String,
    pub proposed_by: String,
    pub approval_id: Option<i64>,
    pub lines: Vec<AdjustmentLine>,
}

impl Adjustment {
    pub fn read(lines: Vec<AdjustmentLine>, incident: Option<String>) -> Option<Self> {
        let incident = incident
            .map(|incident| incident.trim().to_owned())
            .filter(|incident| {
                !incident.is_empty() && incident.chars().count() <= LONGEST_INCIDENT
            })?;
        Self::checked(lines, incident)
    }

    pub fn of(detail: &Value) -> Option<Self> {
        let lines: Vec<AdjustmentLine> = serde_json::from_value(detail["lines"].clone()).ok()?;
        Self::checked(lines, detail["incident"].as_str()?.to_owned())
    }

    fn checked(lines: Vec<AdjustmentLine>, incident: String) -> Option<Self> {
        if lines.len() > MOST_LINES {
            return None;
        }
        let entry = Entry::adjustment("adjustment:check", ledger_lines(&lines)?)?;
        Some(Self {
            amount: entry.debits()?,
            lines,
            incident,
        })
    }

    pub fn detail(&self) -> Value {
        json!({"lines": self.lines, "incident": self.incident})
    }
}

fn ledger_lines(lines: &[AdjustmentLine]) -> Option<Vec<Line>> {
    lines
        .iter()
        .map(|line| {
            Some(Line {
                account: Account::new(
                    AccountType::named(&line.account_type)?,
                    line.account_owner.trim(),
                )?,
                amount: line.amount,
            })
        })
        .collect()
}

pub fn reason_of(reason: &StaffReason) -> Option<Reason> {
    Some(Reason {
        code: ReasonCode::named(reason.code)?,
        note: reason.note.clone(),
        reference: reason.reference.clone(),
        staff: reason.staff.clone(),
    })
}

pub async fn takes_held_money(
    connection: &mut PgConnection,
    adjustment: &Adjustment,
) -> Result<bool, sqlx::Error> {
    let Some(entry) =
        ledger_lines(&adjustment.lines).and_then(|lines| Entry::adjustment("adjustment:", lines))
    else {
        return Ok(false);
    };
    crate::application::takes_what_a_hold_set_aside(connection, &entry)
        .await
        .map_err(|_| sqlx::Error::Protocol("the balance row of an account was not read".to_owned()))
}

const ADJUSTMENT_SUBJECT: &str = "money:adjustment:";

pub fn adjustment_subject(request_id: &str) -> String {
    format!("{ADJUSTMENT_SUBJECT}{request_id}")
}

fn adjustment_entry_key(request_id: &str) -> String {
    format!("adjustment:{request_id}")
}

pub enum Stored {
    Same(Adjusted),
    Other,
}

pub async fn hold_the_request_id(
    connection: &mut PgConnection,
    request_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(adjustment_entry_key(request_id))
        .execute(&mut *connection)
        .await
        .map(|_| ())
}

pub async fn stored_under(
    connection: &mut PgConnection,
    request_id: &str,
    adjustment: &Adjustment,
) -> Result<Option<Stored>, sqlx::Error> {
    let key = adjustment_entry_key(request_id);
    let Some((adjustment_id, amount, incident, proposed_by, approval_id)) =
        sqlx::query_as::<_, (i64, i64, String, String, Option<i64>)>(
            "SELECT adjustment_id, amount, incident, proposed_by, approval_id \
             FROM ledger_adjustment WHERE entry_key = $1",
        )
        .bind(&key)
        .fetch_optional(&mut *connection)
        .await?
    else {
        return Ok(None);
    };
    let mut stored: Vec<AdjustmentLine> = sqlx::query_as::<_, (String, String, i64)>(
        "SELECT account_type, account_owner, amount FROM ledger_line WHERE entry_key = $1",
    )
    .bind(&key)
    .fetch_all(&mut *connection)
    .await?
    .into_iter()
    .map(|(account_type, account_owner, amount)| AdjustmentLine {
        account_type,
        account_owner,
        amount,
    })
    .collect();
    let mut sent: Vec<AdjustmentLine> = adjustment
        .lines
        .iter()
        .map(|line| AdjustmentLine {
            account_owner: line.account_owner.trim().to_owned(),
            ..line.clone()
        })
        .collect();
    let order = |line: &AdjustmentLine| {
        (
            line.account_type.clone(),
            line.account_owner.clone(),
            line.amount,
        )
    };
    stored.sort_by_key(order);
    sent.sort_by_key(order);
    if incident != adjustment.incident || stored != sent {
        return Ok(Some(Stored::Other));
    }
    Ok(Some(Stored::Same(Adjusted {
        adjustment_id,
        entry_key: key,
        amount,
        incident,
        proposed_by,
        approval_id,
        lines: stored,
    })))
}

pub async fn adjust(
    connection: &mut PgConnection,
    adjustment: &Adjustment,
    by: &StaffReason,
    approval_id: Option<i64>,
    request_id: &str,
) -> Result<Adjusted, sqlx::Error> {
    let key = adjustment_entry_key(request_id);
    adjust_under(
        connection,
        Command::adjustment,
        key,
        adjustment,
        by,
        approval_id,
    )
    .await
}

type CommandOfAnAdjustment = fn(Option<&str>, &str, i64, &str, &str) -> Command;

async fn adjust_under(
    connection: &mut PgConnection,
    command: CommandOfAnAdjustment,
    key: String,
    adjustment: &Adjustment,
    by: &StaffReason,
    approval_id: Option<i64>,
) -> Result<Adjusted, sqlx::Error> {
    let entry = ledger_lines(&adjustment.lines)
        .and_then(|lines| Entry::adjustment(&key, lines))
        .ok_or_else(|| sqlx::Error::Protocol("an adjustment that does not balance".to_owned()))?;
    let posting = entry
        .posting()
        .map_err(|_| sqlx::Error::Protocol("an adjustment that cannot be posted".to_owned()))?;
    Books::record(&mut *connection, posting)
        .await
        .map_err(|_| {
            sqlx::Error::Protocol("the ledger did not record the adjustment".to_owned())
        })?;
    let lines = serde_json::to_string(&adjustment.lines)
        .map_err(|_| sqlx::Error::Protocol("the lines of an adjustment are not read".to_owned()))?;
    Books::record_command(
        &mut *connection,
        &command(
            Some(&staff_named(&by.staff)),
            &key,
            adjustment.amount,
            &adjustment.incident,
            &lines,
        ),
        "RECORDED",
        &[key.as_str()],
    )
    .await
    .map_err(|_| sqlx::Error::Protocol("the ledger did not record the command".to_owned()))?;
    let adjustment_id: i64 = sqlx::query_scalar(
        "INSERT INTO ledger_adjustment (entry_key, amount, incident, proposed_by, reason_code, reason, reference, approval_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING adjustment_id",
    )
    .bind(&key)
    .bind(adjustment.amount)
    .bind(&adjustment.incident)
    .bind(&by.staff)
    .bind(by.code)
    .bind(&by.note)
    .bind(by.reference.as_deref().unwrap_or_default())
    .bind(approval_id)
    .fetch_one(&mut *connection)
    .await?;
    info!(
        adjustment_id,
        entry_key = key,
        amount = adjustment.amount,
        incident = adjustment.incident,
        staff = by.staff,
        approval_id,
        "A staff member adjusted the ledger"
    );
    Ok(Adjusted {
        adjustment_id,
        entry_key: key,
        amount: adjustment.amount,
        incident: adjustment.incident.clone(),
        proposed_by: by.staff.clone(),
        approval_id,
        lines: adjustment.lines.clone(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearingOutcome {
    ReceivedByTheBank,
    WrittenOff,
}

impl ClearingOutcome {
    pub fn name(self) -> &'static str {
        match self {
            Self::ReceivedByTheBank => "RECEIVED_BY_THE_BANK",
            Self::WrittenOff => "WRITTEN_OFF",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::ReceivedByTheBank, Self::WrittenOff]
            .into_iter()
            .find(|outcome| outcome.name() == name)
    }

    fn against(self) -> AccountType {
        match self {
            Self::ReceivedByTheBank => AccountType::Bank,
            Self::WrittenOff => AccountType::Adjustments,
        }
    }
}

#[derive(Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct OpenDirectTopUp {
    pub request_id: String,
    pub membership_id: Option<String>,
    pub amount: i64,
    pub opened_at: String,
    pub age_seconds: i64,
    #[serde(skip)]
    pub opened: OffsetDateTime,
}

#[derive(Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct OpenItem {
    pub account_type: String,
    pub account_owner: String,
    pub currency: String,
    pub amount: i64,
    pub opened_at: String,
    pub age_seconds: i64,
    #[serde(skip)]
    pub opened: OffsetDateTime,
}

pub const WITH_OPEN_ITEMS: [AccountType; 3] = [
    AccountType::BankTransferClearing,
    AccountType::DirectTopUpClearing,
    AccountType::RechargeSuspense,
];

macro_rules! open_items_of {
    () => {
        "SELECT line.account_type, line.account_owner, line.currency, \
                sum(line.amount)::bigint AS amount, min(entry.recorded_at) AS opened_at \
         FROM ledger_line line JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
         WHERE line.account_type = $1 \
         GROUP BY line.account_type, line.account_owner, line.currency \
         HAVING sum(line.amount) <> 0"
    };
}

pub async fn open_items(
    pool: &PgPool,
    account: AccountType,
    older_than_seconds: i64,
) -> Result<Vec<OpenItem>, sqlx::Error> {
    open_items_after(pool, account, older_than_seconds, None, MOST_OPEN_ITEMS).await
}

pub async fn open_items_after(
    pool: &PgPool,
    account: AccountType,
    older_than_seconds: i64,
    after: Option<&Mark<OpenItemKey>>,
    limit: i64,
) -> Result<Vec<OpenItem>, sqlx::Error> {
    sqlx::query_as(concat!(
        "SELECT item.account_type, item.account_owner, item.currency, item.amount, \
                to_char(item.opened_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS opened_at, \
                greatest(floor(extract(epoch FROM now() - item.opened_at))::bigint, 0) AS age_seconds, \
                item.opened_at AS opened \
         FROM (",
        open_items_of!(),
        ") item \
         WHERE ($2 = 0 OR item.opened_at <= now() - make_interval(secs => $2)) \
         AND ($3::timestamptz IS NULL OR (item.opened_at, item.currency, item.account_owner) > ($3, $4, $5)) \
         ORDER BY item.opened_at, item.currency, item.account_owner LIMIT $6"
    ))
    .bind(account.name())
    .bind(older_than_seconds as f64)
    .bind(after.map(|mark| mark.since))
    .bind(after.map(|mark| mark.id.currency.as_str()))
    .bind(after.map(|mark| mark.id.owner.as_str()))
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub async fn count_open_items(
    pool: &PgPool,
    account: AccountType,
    older_than_seconds: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(concat!(
        "SELECT count(*) FROM (",
        open_items_of!(),
        ") item WHERE $2 = 0 OR item.opened_at <= now() - make_interval(secs => $2)"
    ))
    .bind(account.name())
    .bind(older_than_seconds as f64)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenItemKey {
    currency: String,
    owner: String,
}

impl MarkId for OpenItemKey {
    fn written(&self) -> String {
        format!("{}{}", self.currency, self.owner)
    }

    fn read(text: &str) -> Option<Self> {
        let currency = text.get(..3)?;
        let owner = text.get(3..)?;
        currency
            .bytes()
            .all(|byte| byte.is_ascii_uppercase())
            .then(|| Self {
                currency: currency.to_owned(),
                owner: owner.to_owned(),
            })
    }
}

pub fn open_item_mark(item: &OpenItem) -> Mark<OpenItemKey> {
    Mark {
        since: item.opened,
        id: OpenItemKey {
            currency: item.currency.clone(),
            owner: item.account_owner.clone(),
        },
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettledDirectTopUp {
    pub request_id: String,
    pub outcome: &'static str,
    pub amount: i64,
    pub adjustment_id: i64,
    pub entry_key: String,
    pub approval_id: Option<i64>,
}

macro_rules! open_direct_top_ups_of {
    () => {
        "SELECT line.account_owner, sum(line.amount)::bigint AS amount, min(entry.recorded_at) AS opened_at \
         FROM ledger_line line JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
         WHERE line.account_type = 'DIRECT_TOP_UP_CLEARING' \
         GROUP BY line.account_owner HAVING sum(line.amount) <> 0"
    };
}

pub async fn open_direct_top_ups(
    pool: &PgPool,
    older_than_seconds: i64,
) -> Result<Vec<OpenDirectTopUp>, sqlx::Error> {
    open_direct_top_ups_after(pool, older_than_seconds, None, MOST_OPEN_ITEMS).await
}

pub async fn open_direct_top_ups_after(
    pool: &PgPool,
    older_than_seconds: i64,
    after: Option<&Mark<String>>,
    limit: i64,
) -> Result<Vec<OpenDirectTopUp>, sqlx::Error> {
    sqlx::query_as(concat!(
        "SELECT item.account_owner AS request_id, change.membership_id::text AS membership_id, \
                item.amount, \
                to_char(item.opened_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS opened_at, \
                greatest(floor(extract(epoch FROM now() - item.opened_at))::bigint, 0) AS age_seconds, \
                item.opened_at AS opened \
         FROM (",
        open_direct_top_ups_of!(),
        ") item \
         LEFT JOIN wallet_change change ON change.request_id = item.account_owner \
         WHERE ($1 = 0 OR item.opened_at <= now() - make_interval(secs => $1)) \
         AND ($2::timestamptz IS NULL OR (item.opened_at, item.account_owner) > ($2, $3)) \
         ORDER BY item.opened_at, item.account_owner LIMIT $4"
    ))
    .bind(older_than_seconds as f64)
    .bind(after.map(|mark| mark.since))
    .bind(after.map(|mark| mark.id.as_str()))
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub async fn count_open_direct_top_ups(
    pool: &PgPool,
    older_than_seconds: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(concat!(
        "SELECT count(*) FROM (",
        open_direct_top_ups_of!(),
        ") item WHERE $1 = 0 OR item.opened_at <= now() - make_interval(secs => $1)"
    ))
    .bind(older_than_seconds as f64)
    .fetch_one(pool)
    .await
}

pub fn open_direct_top_up_mark(item: &OpenDirectTopUp) -> Mark<String> {
    Mark {
        since: item.opened,
        id: item.request_id.clone(),
    }
}

pub async fn open_amount_of_direct_top_up(
    connection: &mut PgConnection,
    request_id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let open: Option<i64> = sqlx::query_scalar(
        "SELECT sum(amount)::bigint FROM ledger_line \
         WHERE account_type = 'DIRECT_TOP_UP_CLEARING' AND account_owner = $1",
    )
    .bind(request_id)
    .fetch_one(connection)
    .await?;
    Ok(open.filter(|amount| *amount > 0))
}

pub async fn settle_direct_top_up(
    connection: &mut PgConnection,
    request_id: &str,
    outcome: ClearingOutcome,
    by: &StaffReason,
    approval_id: Option<i64>,
) -> Result<Option<SettledDirectTopUp>, sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("direct-top-up:{request_id}"))
        .execute(&mut *connection)
        .await?;
    let Some(amount) = open_amount_of_direct_top_up(connection, request_id).await? else {
        return Ok(None);
    };
    let incident: String = format!("Direct top-up {request_id} settled as {}", outcome.name())
        .chars()
        .take(LONGEST_INCIDENT)
        .collect();
    let adjustment = Adjustment {
        lines: vec![
            AdjustmentLine {
                account_type: outcome.against().name().to_owned(),
                account_owner: String::new(),
                amount,
            },
            AdjustmentLine {
                account_type: AccountType::DirectTopUpClearing.name().to_owned(),
                account_owner: request_id.to_owned(),
                amount: -amount,
            },
        ],
        incident,
        amount,
    };
    let key = format!("direct-top-up-settlement:{request_id}");
    let adjusted = adjust_under(
        connection,
        Command::direct_top_up_settlement,
        key,
        &adjustment,
        by,
        approval_id,
    )
    .await?;
    Ok(Some(SettledDirectTopUp {
        request_id: request_id.to_owned(),
        outcome: outcome.name(),
        amount,
        adjustment_id: adjusted.adjustment_id,
        entry_key: adjusted.entry_key,
        approval_id,
    }))
}

#[derive(Clone)]
pub struct PgAloneBook {
    pool: PgPool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AloneRecorded {
    pub recorded: bool,
    pub total_before: i64,
}

impl PgAloneBook {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn record(
        &self,
        action: &AloneAction<'_>,
        limit: i64,
    ) -> Result<AloneRecorded, sqlx::Error> {
        let staff = action.staff.trim();
        let key = format!(
            "{}:{}:{}:{}",
            action.service, action.action, action.subject, staff
        );
        let mut transaction = self.pool.begin().await?;
        let day: String =
            sqlx::query_scalar("SELECT ((now() AT TIME ZONE 'Asia/Seoul')::date)::text")
                .fetch_one(&mut *transaction)
                .await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("staff-alone:{staff}:{day}"))
            .execute(&mut *transaction)
            .await?;
        let total_before: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum(amount), 0)::bigint FROM staff_alone_action \
             WHERE staff = $1 AND business_day = $2::date AND action_key <> $3",
        )
        .bind(staff)
        .bind(&day)
        .bind(&key)
        .fetch_one(&mut *transaction)
        .await?;
        let earlier: Option<i64> =
            sqlx::query_scalar("SELECT amount FROM staff_alone_action WHERE action_key = $1")
                .bind(&key)
                .fetch_optional(&mut *transaction)
                .await?;
        let recorded = match earlier {
            Some(counted) if counted >= action.amount => true,
            _ if total_before > limit => false,
            Some(_) => {
                sqlx::query("UPDATE staff_alone_action SET amount = $2 WHERE action_key = $1")
                    .bind(&key)
                    .bind(action.amount)
                    .execute(&mut *transaction)
                    .await?;
                true
            }
            None => {
                sqlx::query(
                "INSERT INTO staff_alone_action (action_key, staff, business_day, service, action, subject, amount) \
                 VALUES ($1, $2, $3::date, $4, $5, $6, $7)",
            )
            .bind(&key)
            .bind(staff)
            .bind(&day)
            .bind(action.service)
            .bind(action.action)
            .bind(action.subject)
            .bind(action.amount)
            .execute(&mut *transaction)
            .await?;
                true
            }
        };
        transaction.commit().await?;
        info!(
            staff,
            service = action.service,
            action = action.action,
            subject = action.subject,
            amount = action.amount,
            total_before,
            recorded,
            "An action a staff member takes alone was counted toward the day"
        );
        Ok(AloneRecorded {
            recorded,
            total_before,
        })
    }
}

impl AloneBook for PgAloneBook {
    async fn record_alone(&self, action: &AloneAction<'_>, limit: i64) -> AloneToday {
        match self.record(action, limit).await {
            Ok(AloneRecorded {
                recorded: true,
                total_before,
            }) => AloneToday::Total(total_before),
            Ok(AloneRecorded { total_before, .. }) => {
                AloneToday::Total(total_before.max(limit.saturating_add(1)))
            }
            Err(error) => {
                warn!(%error, "The book of actions taken alone failed, so the action waits for approval");
                AloneToday::Unknown
            }
        }
    }
}

enum Approved {
    Adjusted,
    RecordedWithout,
    Held,
}

impl MoneyCarry {
    async fn adjust_approved(&self, request: &ApprovalRequest) -> CarriedOut {
        let (Some(adjustment), Some(request_id)) = (
            Adjustment::of(&request.detail),
            request.subject.strip_prefix(ADJUSTMENT_SUBJECT),
        ) else {
            return CarriedOut::Overtaken("ADJUSTMENT_UNREADABLE".to_owned());
        };
        let written = async {
            let mut transaction = self.pool.begin().await?;
            hold_the_request_id(&mut transaction, request_id).await?;
            let earlier: Option<Option<i64>> = sqlx::query_scalar(
                "SELECT approval_id FROM ledger_adjustment WHERE approval_id = $1 OR entry_key = $2 ORDER BY approval_id = $1 DESC LIMIT 1",
            )
            .bind(request.id)
            .bind(adjustment_entry_key(request_id))
            .fetch_optional(&mut *transaction)
            .await?;
            match earlier {
                Some(Some(approval)) if approval == request.id => {}
                Some(_) => return Ok(Approved::RecordedWithout),
                None => {
                    if takes_held_money(&mut transaction, &adjustment).await? {
                        return Ok(Approved::Held);
                    }
                    adjust(
                        &mut transaction,
                        &adjustment,
                        &request.requester(),
                        Some(request.id),
                        request_id,
                    )
                    .await?;
                }
            }
            carried_out_in(&mut transaction, request.id, "ADJUSTED").await?;
            transaction.commit().await?;
            Ok::<_, sqlx::Error>(Approved::Adjusted)
        };
        match written.await {
            Ok(Approved::Adjusted) => CarriedOut::Done("ADJUSTED".to_owned()),
            Ok(Approved::RecordedWithout) => {
                CarriedOut::Overtaken("ADJUSTMENT_ALREADY_RECORDED".to_owned())
            }
            Ok(Approved::Held) => CarriedOut::NotYet(
                "MERCHANT_MONEY_HELD: the adjustment takes what an open hold set aside of what a merchant is owed"
                    .to_owned(),
            ),
            Err(error) => CarriedOut::NotYet(error.to_string()),
        }
    }

    async fn settle_approved(&self, request: &ApprovalRequest) -> CarriedOut {
        let (Some(request_id), Some(outcome)) = (
            request.detail["requestId"].as_str(),
            request.detail["outcome"]
                .as_str()
                .and_then(ClearingOutcome::named),
        ) else {
            return CarriedOut::Overtaken("SETTLEMENT_UNREADABLE".to_owned());
        };
        let written = async {
            let mut transaction = self.pool.begin().await?;
            let earlier: Option<i64> = sqlx::query_scalar(
                "SELECT adjustment_id FROM ledger_adjustment WHERE approval_id = $1",
            )
            .bind(request.id)
            .fetch_optional(&mut *transaction)
            .await?;
            let settled = earlier.is_some()
                || settle_direct_top_up(
                    &mut transaction,
                    request_id,
                    outcome,
                    &request.requester(),
                    Some(request.id),
                )
                .await?
                .is_some();
            if settled {
                carried_out_in(&mut transaction, request.id, outcome.name()).await?;
                transaction.commit().await?;
            }
            Ok::<_, sqlx::Error>(settled)
        };
        match written.await {
            Ok(true) => CarriedOut::Done(outcome.name().to_owned()),
            Ok(false) => CarriedOut::Overtaken("CLEARING_ITEM_NOT_OPEN".to_owned()),
            Err(error) => CarriedOut::NotYet(error.to_string()),
        }
    }

    async fn resolve_approved(&self, request: &ApprovalRequest) -> CarriedOut {
        let (Some(request_id), Some(resolution), Some(reason)) = (
            request.detail["requestId"].as_str(),
            request.detail["outcome"]
                .as_str()
                .and_then(Resolution::named),
            reason_of(&request.requester()),
        ) else {
            return CarriedOut::Overtaken("RESOLUTION_UNREADABLE".to_owned());
        };
        match self
            .money
            .resolve_review(request_id, resolution, &reason, Some(request.id))
            .await
        {
            Ok(()) => CarriedOut::Done(resolution.name().to_owned()),
            Err(ReviewFailed::NotInReview) => CarriedOut::Overtaken("NOT_IN_REVIEW".to_owned()),
            Err(ReviewFailed::TopUpsRetired) => CarriedOut::Overtaken(TOP_UPS_RETIRED.to_owned()),
            Err(ReviewFailed::Refused(refusal)) if refusal.may_pass_without_a_person() => {
                CarriedOut::NotYet(refusal.name().to_owned())
            }
            Err(ReviewFailed::Refused(refusal)) => CarriedOut::Overtaken(refusal.name().to_owned()),
            Err(ReviewFailed::NotPosted(defect)) => {
                crate::adapter::defects::note(&self.pool, &defect, "approval: resolve a review")
                    .await;
                CarriedOut::NotYet(format!(
                    "{}: the entry {} cannot be posted, {}",
                    crate::domain::ENTRY_NOT_POSTABLE,
                    defect.entry_key,
                    defect.reason.name()
                ))
            }
            Err(ReviewFailed::StoreFailed) => {
                CarriedOut::NotYet("the store failed to resolve the review".to_owned())
            }
        }
    }
}

impl CarryOut for MoneyCarry {
    async fn carry_out(&self, request: &ApprovalRequest) -> CarriedOut {
        #[cfg(feature = "failpoints")]
        fail_parallel::fail_point!(
            self.failpoints.clone(),
            crate::failpoints::APPROVAL_BEFORE_CARRY_OUT
        );
        match request.action.as_str() {
            LEDGER_ADJUSTMENT => self.adjust_approved(request).await,
            RESOLVE_REVIEW => self.resolve_approved(request).await,
            SETTLE_DIRECT_TOP_UP => self.settle_approved(request).await,
            other => CarriedOut::Overtaken(format!("UNKNOWN_ACTION {other}")),
        }
    }

    async fn still_fits(&self, request: &ApprovalRequest) -> Option<bool> {
        match request.action.as_str() {
            RESOLVE_REVIEW => {
                let request_id = request.detail["requestId"].as_str()?;
                self.money
                    .in_review(request_id)
                    .await
                    .ok()
                    .map(|change| change.is_some())
            }
            SETTLE_DIRECT_TOP_UP => {
                let request_id = request.detail["requestId"].as_str()?;
                let mut connection = self.pool.acquire().await.ok()?;
                open_amount_of_direct_top_up(&mut connection, request_id)
                    .await
                    .ok()
                    .map(|open| open.is_some())
            }
            _ => Some(true),
        }
    }
}
