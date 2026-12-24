use jaypay_common::{approval_book::carried_out_in, database::Database, trace_context::carried};
use jaypay_top_up_review::RefundObserved;
use outlast::deadline::DeadlineId;
use outlast::events::{Appended, Expected, NewEvent, Stream, append};
use outlast::outbox::Wake;
use outlast::saga::Saga;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{
    FromRow, PgConnection, Postgres, Row, Transaction,
    migrate::{MigrateError, Migrator},
    types::Json,
};
use std::{
    collections::HashMap,
    time::{Duration, SystemTime},
};
use time::OffsetDateTime;
use tokio::time::sleep;
use tracing::{error, warn};
use uuid::Uuid;

use crate::{
    adapter::facts::ENTRY_POSTED_KIND,
    adapter::notices::{THE_EVENTS, TOLD_FROM},
    adapter::payout_control,
    adapter::recharge::{
        CHARGE, CHECK_ACCOUNT, CHECK_MEMBERSHIP, ROLL_BACK, Recharge, RechargeOrder, STEPS,
        TIMEOUT, WALLET_RECHARGED, WalletRecharged, key_of_the_notices,
    },
    application::{
        Books, ChangeKept, CommandKept, DRAIN_VERSION, LineKept, NewRetirement, OldTopUpsAsked,
        RecordsAsked, RefundLineBy, RequestIdRecords, Retirement, RetirementMethod,
        RetirementState, Store, StoreFailed, SuspenseKept, TopUpDrain, Work,
    },
    domain::{
        Account, AccountType, BalanceRow, BankClaim, ChangeStatus, ChangeType, ClaimOf,
        ClaimStatus, DeadlineRunAgain, Entry, EventsAndJournal, KEY_PREFIXES_OF_THE_LEDGER,
        LateDeadline, LateMessage, LegacyNotice, LegacyNotices, Line, MerchantLedger,
        MerchantLedgerPage, MerchantLedgers, MessageCancelled, MessageNamed, MessageSentAgain,
        MessageSetAside, ObligationProvenance, ObligationUnproven, OldTopUp, OpenedTopUp,
        PayableCover, PaymentRefund, PayoutGate, PayoutObligation, Posting, RegisteredAccount,
        Review, ReviewAction, ReviewActionKept, ReviewEvidence, ReviewState, SetAsideMessage,
        TopUp, Wallet, WalletChange, WalletEvent, WalletEventMismatches, holds_the_recharge_of,
    },
    ledger::{Command, FINGERPRINT_VERSION, Recorded, Scope},
};

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

const MIGRATIONS_OF_MONEY: &str =
    "SELECT pg_try_advisory_lock(hashtext('money-service migrations'))";
const MIGRATIONS_OF_MONEY_LOOKED_AT_AGAIN: Duration = Duration::from_millis(200);
const MIGRATIONS_OF_MONEY_DONE: &str =
    "SELECT pg_advisory_unlock(hashtext('money-service migrations'))";
const NO_LIMIT_ON_LOCKS: &str = "SET lock_timeout = 0";
const NO_LIMIT_ON_STATEMENTS: &str = "SET statement_timeout = 0";
const NO_LIMIT_ON_TRANSACTIONS: &str = "SET transaction_timeout = 0";
const INDEX_BUILT_CONCURRENTLY: &str = "ledger_entry_posting_xid";
const INDEX_AS_ITS_MIGRATION_BUILDS_IT: &str =
    "CREATE INDEX ledger_entry_posting_xid ON public.ledger_entry USING btree (posting_xid)";
const INDEX_AS_IT_IS: &str = "SELECT indisvalid AND indisready, pg_get_indexdef(indexrelid) \
     FROM pg_index WHERE indexrelid = to_regclass($1)";
const INDEX_DROPPED: &str = "DROP INDEX CONCURRENTLY IF EXISTS ledger_entry_posting_xid";
const MIGRATION_OF_THE_INDEX: i64 = 57;
const MIGRATION_RECORDED: &str =
    "SELECT EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version = $1 AND success)";
const LOCK_NOT_AVAILABLE: &str = "55P03";
const DEADLOCK_DETECTED: &str = "40P01";
pub const MIGRATION_ATTEMPTS: u32 = 60;
pub const MIGRATION_PAUSE: Duration = Duration::from_secs(1);

pub(crate) async fn held_for_migrations(alone: &mut PgConnection) -> Result<(), MigrateError> {
    sqlx::query(NO_LIMIT_ON_LOCKS).execute(&mut *alone).await?;
    sqlx::query(NO_LIMIT_ON_STATEMENTS)
        .execute(&mut *alone)
        .await?;
    sqlx::query(NO_LIMIT_ON_TRANSACTIONS)
        .execute(&mut *alone)
        .await?;
    while !sqlx::query_scalar::<_, bool>(MIGRATIONS_OF_MONEY)
        .fetch_one(&mut *alone)
        .await?
    {
        sleep(MIGRATIONS_OF_MONEY_LOOKED_AT_AGAIN).await;
    }
    Ok(())
}

pub(crate) async fn released(alone: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query(MIGRATIONS_OF_MONEY_DONE)
        .execute(&mut *alone)
        .await
        .map(drop)
}

pub(crate) async fn applied(
    alone: &mut PgConnection,
    until: Option<i64>,
) -> Result<(), MigrateError> {
    drop_an_index_left_by_a_build_that_did_not_end(alone).await?;
    let mut migrator = migrations();
    migrator.set_ignore_missing(true);
    migrator.set_locking(false);
    let mut attempt = 1;
    loop {
        let run = match until {
            Some(last) => migrator.run_to(last, &mut *alone).await,
            None => migrator.run(&mut *alone).await,
        };
        match run {
            Err(failure) if lock_was_not_available(&failure) && attempt < MIGRATION_ATTEMPTS => {
                warn!(
                    attempt,
                    error = %failure,
                    "A migration did not get the locks of the ledger in time, and is tried again"
                );
                attempt += 1;
                sleep(MIGRATION_PAUSE).await;
            }
            Err(failure)
                if lost_a_deadlock_in_a_transaction(&migrator, &failure)
                    && attempt < MIGRATION_ATTEMPTS =>
            {
                warn!(
                    attempt,
                    error = %failure,
                    "A migration in a transaction lost a deadlock, left nothing behind and is tried again"
                );
                attempt += 1;
                sleep(MIGRATION_PAUSE).await;
            }
            migrated => return migrated,
        }
    }
}

async fn drop_an_index_left_by_a_build_that_did_not_end(
    alone: &mut PgConnection,
) -> Result<(), sqlx::Error> {
    let found: Option<(bool, String)> = sqlx::query_as(INDEX_AS_IT_IS)
        .bind(INDEX_BUILT_CONCURRENTLY)
        .fetch_optional(&mut *alone)
        .await?;
    let Some((usable, definition)) = found else {
        return Ok(());
    };
    if usable && definition == INDEX_AS_ITS_MIGRATION_BUILDS_IT {
        return Ok(());
    }
    let recorded: bool = sqlx::query_scalar(MIGRATION_RECORDED)
        .bind(MIGRATION_OF_THE_INDEX)
        .fetch_one(&mut *alone)
        .await?;
    if recorded {
        error!(
            index = INDEX_BUILT_CONCURRENTLY,
            usable,
            definition,
            "An index whose migration is recorded is not the one it built, and is left for a person to look at"
        );
        return Ok(());
    }
    warn!(
        index = INDEX_BUILT_CONCURRENTLY,
        usable,
        definition,
        "An index that a migration builds concurrently is left from a build that did not end, so it is dropped and built again"
    );
    sqlx::query(INDEX_DROPPED).execute(&mut *alone).await?;
    Ok(())
}

fn lost_a_deadlock_in_a_transaction(migrator: &Migrator, failure: &MigrateError) -> bool {
    let MigrateError::ExecuteMigration(error, version) = failure else {
        return false;
    };
    let in_a_transaction = migrator
        .iter()
        .any(|migration| migration.version == *version && !migration.no_tx);
    in_a_transaction
        && error
            .as_database_error()
            .and_then(|database| database.code())
            .is_some_and(|code| code == DEADLOCK_DETECTED)
}

fn lock_was_not_available(failure: &MigrateError) -> bool {
    let (MigrateError::Execute(error) | MigrateError::ExecuteMigration(error, _)) = failure else {
        return false;
    };
    error
        .as_database_error()
        .and_then(|database| database.code())
        .is_some_and(|code| code == LOCK_NOT_AVAILABLE)
}

macro_rules! counted {
    () => {
        "($1::bigint IS NULL OR entry.counted_up_to IS NULL OR entry.counted_up_to <= $1)"
    };
}

pub struct PgMoney {
    database: Database,
    recharge: Recharge,
    steps: Option<Wake>,
}

#[derive(FromRow)]
struct MerchantLedgerRow {
    merchant_id: String,
    payables: i64,
    open_payouts: i64,
    confirmed_payouts: i64,
    refunds: i64,
    receivable: i64,
}

impl PgMoney {
    pub fn new(database: Database, recharge: Recharge, steps: Option<Wake>) -> Self {
        Self {
            database,
            recharge,
            steps,
        }
    }

    pub fn pool(&self) -> &sqlx::PgPool {
        self.database.pool()
    }
}

pub struct PgWork {
    transaction: Transaction<'static, Postgres>,
    recharge: Recharge,
    steps: Option<Wake>,
    started_a_recharge: bool,
}

#[derive(FromRow)]
struct ChangeRow {
    request_id: String,
    membership_id: i64,
    change_type: String,
    amount: i64,
    status: String,
}

impl TryFrom<ChangeRow> for WalletChange {
    type Error = StoreFailed;

    fn try_from(row: ChangeRow) -> Result<Self, StoreFailed> {
        let (Some(change_type), Some(status)) = (
            ChangeType::named(&row.change_type),
            ChangeStatus::named(&row.status),
        ) else {
            error!(
                request_id = row.request_id,
                change_type = row.change_type,
                status = row.status,
                "A wallet change has a type or a status nobody knows"
            );
            return Err(StoreFailed);
        };
        if row.amount <= 0 {
            error!(
                request_id = row.request_id,
                amount = row.amount,
                "A wallet change has an amount that is not positive"
            );
            return Err(StoreFailed);
        }
        Ok(Self {
            request_id: row.request_id,
            membership_id: row.membership_id.to_string(),
            change_type,
            amount: row.amount,
            status,
        })
    }
}

macro_rules! late_deadline {
    () => {
        "failed_at IS NOT NULL OR LEAST(first_due_at, due_at) <= now() - make_interval(secs => $1)"
    };
}

#[derive(FromRow)]
struct OpenedTopUpRow {
    request_id: String,
    membership_id: i64,
    change_type: String,
    amount: i64,
    status: String,
    credited: i64,
    held: i64,
}

#[derive(FromRow)]
struct ReviewActionRow {
    action: String,
    outcome: String,
    observed: Option<String>,
    staff: String,
    reason_code: Option<String>,
    reference: Option<String>,
    reason: String,
    acted_at: OffsetDateTime,
}

#[derive(FromRow)]
struct LateDeadlineRow {
    id: Uuid,
    kind: String,
    payload: Value,
    attempts: i32,
    last_error: Option<String>,
    failed: bool,
    since: OffsetDateTime,
    late: f64,
}

#[derive(FromRow)]
struct LateOutboxRow {
    message_id: Uuid,
    key: String,
    kind: String,
    payload: Value,
    attempts: i32,
    last_error: Option<String>,
    published_at: OffsetDateTime,
    waited: f64,
}

#[derive(FromRow)]
struct DrainRow {
    running: i64,
    in_review: i64,
    unsettled: i64,
    held: i64,
    refunds: i64,
    messages: i64,
    deadlines: i64,
    approvals: i64,
    set_aside: i64,
    notices: i64,
    unknown: i64,
    starts_top_ups: bool,
}

#[derive(FromRow)]
struct SetAsideRow {
    message_id: Uuid,
    request_id: String,
    membership_id: String,
    attempts: i32,
    last_error: Option<String>,
    set_aside_at: OffsetDateTime,
    age: f64,
}

#[derive(FromRow)]
struct LineRow {
    account_type: String,
    account_owner: String,
    amount: i64,
}

#[derive(FromRow)]
struct WalletRow {
    member_money_id: i64,
    membership_id: i64,
    balance: i64,
}

macro_rules! to_review {
    () => {
        "SELECT request_id, membership_id::text AS membership_id, amount, \
         status AS state, review_needed_at, review_attempts, review_error, \
         NULL::uuid AS deadline_id, request_id AS row_key FROM wallet_change \
         WHERE status IN ('ROLLBACK_UNCONFIRMED', 'CHARGE_REFUSED_BUT_MOVED') \
         AND review_needed_at IS NOT NULL \
         AND NOT EXISTS (SELECT 1 FROM ledger_top_up_opened opened \
         WHERE opened.request_id = wallet_change.request_id) \
         UNION ALL \
         SELECT change.request_id, change.membership_id::text, change.amount, \
         'DEADLINE_FAILED', deadline.failed_at, deadline.attempts, deadline.last_error, \
         deadline.id, deadline.id::text FROM outlast_deadline deadline \
         JOIN wallet_change change ON change.request_id = deadline.payload #>> '{}' \
         WHERE deadline.failed_at IS NOT NULL"
    };
}

#[derive(FromRow)]
struct ReviewRow {
    request_id: String,
    membership_id: String,
    amount: i64,
    state: String,
    review_needed_at: OffsetDateTime,
    review_attempts: Option<i32>,
    review_error: Option<String>,
    deadline_id: Option<Uuid>,
}

#[derive(FromRow)]
struct KeptChangeRow {
    request_id: String,
    membership_id: String,
    change_type: String,
    amount: i64,
    status: String,
    requested_at: OffsetDateTime,
    refunds_another: bool,
    review_needed: bool,
}

#[derive(FromRow)]
struct KeptCommandRow {
    scope: String,
    business_id: String,
    operation: String,
    fingerprint: String,
    fingerprint_version: i16,
    result: String,
}

#[derive(FromRow)]
struct TopUpRow {
    request_id: String,
    amount: i64,
    status: String,
    requested_at: OffsetDateTime,
}

#[derive(FromRow)]
struct OldTopUpRow {
    request_id: String,
    membership_id: i64,
    amount: i64,
    status: String,
    requested_at: OffsetDateTime,
    running: bool,
    in_review: bool,
}

#[derive(FromRow)]
struct ChangedWallet {
    before: Option<i64>,
    recorded: Option<i64>,
}

const WALLET_STREAM: &str = "wallet";

const WALLETS_NOT_MATCHING_EVENTS: &str = "\
    WITH imported AS ( \
        SELECT stream_id, max(version) AS version FROM outlast_event \
        WHERE stream_kind = 'wallet' AND event_type = 'wallet-balance-imported' GROUP BY stream_id \
    ), folded AS ( \
        SELECT event.stream_id, sum(CASE \
            WHEN event.event_type = 'wallet-balance-imported' THEN (event.payload->>'balance')::bigint \
            WHEN event.event_type IN ('wallet-charged-from-bank', 'wallet-topped-up', 'wallet-remittance-received', 'wallet-refunded') \
                THEN (event.payload->>'amount')::bigint \
            WHEN event.event_type IN ('wallet-withdrawn', 'wallet-transferred-to-bank', 'wallet-paid', 'wallet-hold-captured') \
                THEN -(event.payload->>'amount')::bigint \
            ELSE 0 END)::bigint AS balance \
        FROM outlast_event event LEFT JOIN imported ON imported.stream_id = event.stream_id \
        WHERE event.stream_kind = 'wallet' AND event.version >= coalesce(imported.version, 0) \
        GROUP BY event.stream_id \
    ) \
    SELECT count(*) FROM wallet LEFT JOIN folded ON folded.stream_id = wallet.membership_id::text \
    WHERE wallet.recorded_balance IS NOT NULL AND wallet.recorded_balance <> coalesce(folded.balance, 0)";

macro_rules! events_not_matching_the_journal {
    () => {
        "\
    WITH imported AS ( \
        SELECT stream_id, max(version) AS version FROM outlast_event \
        WHERE stream_kind = 'wallet' AND event_type = 'wallet-balance-imported' GROUP BY stream_id \
    ), folded AS ( \
        SELECT event.stream_id, sum(CASE \
            WHEN event.event_type = 'wallet-balance-imported' THEN (event.payload->>'balance')::bigint \
            WHEN event.event_type IN ('wallet-charged-from-bank', 'wallet-topped-up', 'wallet-remittance-received', 'wallet-refunded') \
                THEN (event.payload->>'amount')::bigint \
            WHEN event.event_type IN ('wallet-withdrawn', 'wallet-transferred-to-bank', 'wallet-paid', 'wallet-hold-captured') \
                THEN -(event.payload->>'amount')::bigint \
            ELSE 0 END)::bigint AS balance \
        FROM outlast_event event LEFT JOIN imported ON imported.stream_id = event.stream_id \
        WHERE event.stream_kind = 'wallet' AND event.version >= coalesce(imported.version, 0) \
        GROUP BY event.stream_id \
    ), journal AS ( \
        SELECT account_owner AS membership_id, -sum(amount) AS balance FROM ledger_line \
        WHERE account_type = 'WALLET' GROUP BY account_owner \
    ), mismatched AS ( \
        SELECT wallet.membership_id, coalesce(folded.balance, 0)::bigint AS event_balance, \
               coalesce(journal.balance, 0)::bigint AS journal_balance \
        FROM wallet LEFT JOIN folded ON folded.stream_id = wallet.membership_id::text \
             LEFT JOIN journal ON journal.membership_id = wallet.membership_id::text \
        WHERE wallet.recorded_balance IS NOT NULL \
          AND coalesce(folded.balance, 0) <> coalesce(journal.balance, 0) \
    ) "
    };
}

fn payload_of(event: &WalletEvent) -> Value {
    match event {
        WalletEvent::Opened => json!({}),
        WalletEvent::BalanceImported { balance } => json!({ "balance": balance }),
        WalletEvent::ChargedFromBank { request_id, amount }
        | WalletEvent::ToppedUp { request_id, amount }
        | WalletEvent::RemittanceReceived { request_id, amount }
        | WalletEvent::Withdrawn { request_id, amount }
        | WalletEvent::TransferredToBank { request_id, amount } => {
            json!({ "requestId": request_id, "amount": amount })
        }
        WalletEvent::Refunded {
            request_id,
            refunded_request_id,
            amount,
        } => json!({
            "requestId": request_id,
            "refundedRequestId": refunded_request_id,
            "amount": amount,
        }),
        WalletEvent::Paid {
            request_id,
            merchant_id,
            amount,
        } => json!({ "requestId": request_id, "merchantId": merchant_id, "amount": amount }),
        WalletEvent::HoldCaptured { hold_key, amount } => {
            json!({ "holdKey": hold_key, "amount": amount })
        }
    }
}

pub fn wallet_event(event_type: &str, payload: &Value) -> Option<WalletEvent> {
    let text = |field: &str| payload.get(field)?.as_str().map(str::to_owned);
    let number = |field: &str| payload.get(field)?.as_i64();
    Some(match event_type {
        "wallet-opened" => WalletEvent::Opened,
        "wallet-balance-imported" => WalletEvent::BalanceImported {
            balance: number("balance")?,
        },
        "wallet-charged-from-bank" => WalletEvent::ChargedFromBank {
            request_id: text("requestId")?,
            amount: number("amount")?,
        },
        "wallet-topped-up" => WalletEvent::ToppedUp {
            request_id: text("requestId")?,
            amount: number("amount")?,
        },
        "wallet-remittance-received" => WalletEvent::RemittanceReceived {
            request_id: text("requestId")?,
            amount: number("amount")?,
        },
        "wallet-refunded" => WalletEvent::Refunded {
            request_id: text("requestId")?,
            refunded_request_id: text("refundedRequestId")?,
            amount: number("amount")?,
        },
        "wallet-withdrawn" => WalletEvent::Withdrawn {
            request_id: text("requestId")?,
            amount: number("amount")?,
        },
        "wallet-transferred-to-bank" => WalletEvent::TransferredToBank {
            request_id: text("requestId")?,
            amount: number("amount")?,
        },
        "wallet-paid" => WalletEvent::Paid {
            request_id: text("requestId")?,
            merchant_id: text("merchantId")?,
            amount: number("amount")?,
        },
        "wallet-hold-captured" => WalletEvent::HoldCaptured {
            hold_key: text("holdKey")?,
            amount: number("amount")?,
        },
        _ => return None,
    })
}

pub async fn take_what_a_hold_reserved(
    connection: &mut PgConnection,
    membership_id: &str,
    event: &WalletEvent,
) -> Result<bool, StoreFailed> {
    let changed = sqlx::query_as::<_, ChangedWallet>(
        "UPDATE wallet SET balance = balance + $2, recorded_balance = balance + $2, \
         reserved = reserved + $2 \
         WHERE membership_id = $1 AND reserved + $2 >= 0 AND balance + $2 >= 0 \
         RETURNING old.balance AS before, old.recorded_balance AS recorded",
    )
    .bind(member_number(membership_id)?)
    .bind(event.change())
    .fetch_optional(&mut *connection)
    .await
    .map_err(failed)?;
    match changed {
        Some(changed) => record_change_of_a_wallet(connection, membership_id, &changed, event)
            .await
            .map(|()| true),
        None => Ok(false),
    }
}

async fn record_change_of_a_wallet(
    connection: &mut PgConnection,
    membership_id: &str,
    changed: &ChangedWallet,
    event: &WalletEvent,
) -> Result<(), StoreFailed> {
    let lead = match changed.before {
        None => Some(WalletEvent::Opened),
        Some(balance) if changed.recorded != Some(balance) => {
            Some(WalletEvent::BalanceImported { balance })
        }
        Some(_) => None,
    };
    let events: Vec<WalletEvent> = lead.into_iter().chain([event.clone()]).collect();
    record_wallet_events(connection, membership_id, &events).await
}

fn event_id(membership_id: &str, event: &WalletEvent) -> Uuid {
    match (event, event.request_id()) {
        (_, Some(request_id)) => event_id_of_a_request(event.name(), request_id),
        (WalletEvent::Opened, None) => event_id_of_a_request(event.name(), membership_id),
        _ => Uuid::new_v4(),
    }
}

pub(super) fn event_id_of_a_request(name: &str, request_id: &str) -> Uuid {
    let digest = Sha256::digest(format!("{name}:{request_id}").as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}

async fn record_wallet_events(
    connection: &mut PgConnection,
    membership_id: &str,
    events: &[WalletEvent],
) -> Result<(), StoreFailed> {
    let mut known = carried();
    known.insert(TOLD_FROM.to_owned(), THE_EVENTS.to_owned());
    let events = events
        .iter()
        .map(|event| {
            NewEvent::new(event.name(), &payload_of(event)).and_then(|new| {
                new.with_id(event_id(membership_id, event))
                    .with_metadata(&known)
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|failure| {
            error!(error = %failure, "A wallet event could not be written as JSON");
            StoreFailed
        })?;
    let stream = Stream::new(WALLET_STREAM, membership_id);
    match append(connection, &stream, Expected::Any, &events).await {
        Ok(Appended::Written { .. }) => Ok(()),
        Ok(Appended::Repeated { .. }) => {
            error!(
                membership_id,
                "The wallet changed for an event that its stream already holds"
            );
            Err(StoreFailed)
        }
        Err(failure) => {
            error!(membership_id, error = %failure, "The events of the wallet were not recorded");
            Err(StoreFailed)
        }
    }
}

async fn locked_balance_row(
    connection: &mut PgConnection,
    account: &Account,
) -> Result<Option<(i64, i64)>, StoreFailed> {
    sqlx::query_as(
        "SELECT booked, reserved FROM account_balance \
         WHERE account_type = $1 AND account_owner = $2 AND currency = 'KRW' FOR UPDATE",
    )
    .bind(account.kind.name())
    .bind(&account.owner)
    .fetch_optional(&mut *connection)
    .await
    .map_err(failed)
}

fn member_number(membership_id: &str) -> Result<i64, StoreFailed> {
    membership_id.parse().map_err(|_| {
        error!(membership_id, "A membership id is not a number");
        StoreFailed
    })
}

fn account_type(name: &str) -> Result<AccountType, StoreFailed> {
    AccountType::named(name).ok_or_else(|| {
        error!(
            account_type = name,
            "A ledger line names an account type nobody knows"
        );
        StoreFailed
    })
}

async fn drain_in(connection: &mut PgConnection) -> Result<TopUpDrain, sqlx::Error> {
    let left: DrainRow = sqlx::query_as(
        "WITH suspense AS (SELECT line.account_owner FROM ledger_line line WHERE line.account_type = 'RECHARGE_SUSPENSE' \
             GROUP BY line.account_owner HAVING sum(line.amount) <> 0), \
         own AS (SELECT change.request_id, change.status, change.review_needed_at FROM wallet_change change \
             WHERE change.change_type = 'INCREASE' AND change.refunded_request_id IS NULL \
             AND change.status NOT IN ('SUCCEEDED', 'FAILED', 'VOIDED') \
             AND NOT EXISTS (SELECT 1 FROM ledger_top_up_opened opened WHERE opened.request_id = change.request_id) \
             UNION ALL \
             SELECT change.request_id, change.status, change.review_needed_at FROM suspense \
             JOIN wallet_change change ON change.request_id = suspense.account_owner \
             WHERE change.change_type = 'INCREASE' AND change.refunded_request_id IS NULL \
             AND change.status IN ('SUCCEEDED', 'FAILED', 'VOIDED') \
             AND NOT EXISTS (SELECT 1 FROM ledger_top_up_opened opened WHERE opened.request_id = change.request_id)), \
         running AS (SELECT saga.id FROM outlast_saga saga WHERE saga.kind = $1 AND saga.ended_at IS NULL), \
         last_asked AS (SELECT DISTINCT ON (action.request_id) action.request_id, action.observed FROM review_action action \
             WHERE action.action = 'ASK_AGAIN' ORDER BY action.request_id, action.action_id DESC) \
         SELECT (SELECT count(*) FROM running) AS running, \
         (SELECT count(*) FROM own WHERE own.status IN ('ROLLBACK_UNCONFIRMED', 'CHARGE_REFUSED_BUT_MOVED') AND own.review_needed_at IS NOT NULL) AS in_review, \
         (SELECT count(*) FROM own WHERE own.status NOT IN ('SUCCEEDED', 'FAILED', 'VOIDED') \
             AND NOT (own.status IN ('ROLLBACK_UNCONFIRMED', 'CHARGE_REFUSED_BUT_MOVED') AND own.review_needed_at IS NOT NULL) \
             AND NOT EXISTS (SELECT 1 FROM running WHERE running.id = own.request_id)) AS unsettled, \
         (SELECT count(*) FROM own JOIN suspense ON suspense.account_owner = own.request_id \
             WHERE own.status IN ('SUCCEEDED', 'FAILED', 'VOIDED')) AS held, \
         (SELECT count(*) FROM own JOIN last_asked asked ON asked.request_id = own.request_id \
             WHERE own.status IN ('ROLLBACK_UNCONFIRMED', 'CHARGE_REFUSED_BUT_MOVED') AND own.review_needed_at IS NOT NULL \
             AND asked.observed = $7) AS refunds, \
         (SELECT count(*) FROM outlast_outbox message WHERE message.kind = ANY($2)) AS messages, \
         (SELECT count(*) FROM outlast_deadline deadline WHERE deadline.kind = $3) AS deadlines, \
         (SELECT count(*) FROM approval_request approval WHERE approval.action = $4 AND approval.status IN ('WAITING', 'APPROVED')) AS approvals, \
         (SELECT count(*) FROM wallet_recharged_set_aside aside WHERE aside.sent_again_at IS NULL) AS set_aside, \
         (SELECT count(*) FROM outlast_outbox message WHERE message.kind = $5) AS notices, \
         (SELECT count(*) FROM outlast_outbox message WHERE message.kind <> ALL($2) AND message.kind NOT IN ($5, $6)) \
         + (SELECT count(*) FROM outlast_deadline deadline WHERE deadline.kind <> $3) \
         + (SELECT count(*) FROM outlast_saga saga WHERE saga.kind <> $1 AND saga.ended_at IS NULL) AS unknown, \
         (SELECT closed_at IS NULL FROM top_up_admission) AS starts_top_ups",
    )
    .bind(Recharge::KIND)
    .bind(STEPS.as_slice())
    .bind(TIMEOUT)
    .bind(crate::adapter::approvals::RESOLVE_REVIEW)
    .bind(WALLET_RECHARGED)
    .bind(ENTRY_POSTED_KIND)
    .bind(RefundObserved::Requested.name())
    .fetch_one(&mut *connection)
    .await?;
    Ok(TopUpDrain {
        running: left.running,
        in_review: left.in_review,
        unsettled: left.unsettled,
        held: left.held,
        refunds: left.refunds,
        messages: left.messages,
        deadlines: left.deadlines,
        approvals: left.approvals,
        set_aside: left.set_aside,
        notices: left.notices,
        unknown: left.unknown,
        starts_top_ups: left.starts_top_ups,
    })
}

pub async fn legacy_top_up_work(pool: &sqlx::PgPool) -> Result<(TopUpDrain, bool), sqlx::Error> {
    let mut snapshot = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *snapshot)
        .await?;
    let drain = drain_in(&mut snapshot).await?;
    let retired = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM top_up_retirement)")
        .fetch_one(&mut *snapshot)
        .await?;
    Ok((drain, retired))
}

pub async fn retired_until_the_commit(connection: &mut PgConnection) -> Result<bool, sqlx::Error> {
    sqlx::query("SELECT 1 FROM top_up_admission FOR SHARE")
        .execute(&mut *connection)
        .await?;
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM top_up_retirement)")
        .fetch_one(&mut *connection)
        .await
}

#[derive(FromRow)]
struct RetirementRow {
    retirement_id: Uuid,
    method: String,
    drain_version: i32,
    admission_closed_at: OffsetDateTime,
    certified_at: OffsetDateTime,
    certified_by: String,
    reason_code: String,
    reason_note: String,
    reason_reference: Option<String>,
    legacy_top_ups: i64,
    notices_expected: i64,
    notice_set_digest: String,
    notice_evidence_digest: String,
    notice_evidence_reference: String,
}

const RETIREMENT_COLUMNS: &str = "retirement_id, method, drain_version, admission_closed_at, certified_at, certified_by, \
     reason_code, reason_note, reason_reference, legacy_top_ups, notices_expected, notice_set_digest, \
     notice_evidence_digest, notice_evidence_reference";

impl TryFrom<RetirementRow> for Retirement {
    type Error = StoreFailed;

    fn try_from(row: RetirementRow) -> Result<Self, StoreFailed> {
        let Some(method) = RetirementMethod::named(&row.method) else {
            error!(
                method = row.method,
                "top_up_retirement holds a method this version does not know"
            );
            return Err(StoreFailed);
        };
        Ok(Self {
            retirement_id: row.retirement_id,
            method,
            drain_version: row.drain_version,
            admission_closed_at: row.admission_closed_at,
            certified_at: row.certified_at,
            certified_by: row.certified_by,
            reason_code: row.reason_code,
            reason_note: row.reason_note,
            reason_reference: row.reason_reference,
            legacy_top_ups: row.legacy_top_ups,
            notices_expected: row.notices_expected,
            notice_set_digest: row.notice_set_digest,
            notice_evidence_digest: row.notice_evidence_digest,
            notice_evidence_reference: row.notice_evidence_reference,
        })
    }
}

async fn retirement_in(connection: &mut PgConnection) -> Result<Option<Retirement>, StoreFailed> {
    let row: Option<RetirementRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {RETIREMENT_COLUMNS} FROM top_up_retirement"
    )))
    .fetch_optional(&mut *connection)
    .await
    .map_err(failed)?;
    row.map(Retirement::try_from).transpose()
}

#[derive(FromRow)]
struct LegacyNoticeRow {
    message_id: String,
    request_id: String,
    membership_id: String,
    amount: String,
    recharged_at: String,
}

async fn legacy_notices_in(
    connection: &mut PgConnection,
) -> Result<Vec<LegacyNotice>, StoreFailed> {
    let rows: Vec<LegacyNoticeRow> = sqlx::query_as(
        "SELECT message_id::text AS message_id, request_id, membership_id, \
         coalesce(payload ->> 'amount', '') AS amount, coalesce(payload ->> 'rechargedAt', '') AS recharged_at \
         FROM wallet_recharged_set_aside WHERE sent_again_at IS NOT NULL ORDER BY message_id",
    )
    .fetch_all(&mut *connection)
    .await
    .map_err(failed)?;
    Ok(rows
        .into_iter()
        .map(|row| LegacyNotice {
            message_id: row.message_id,
            request_id: row.request_id,
            membership_id: row.membership_id,
            amount: row.amount,
            recharged_at: row.recharged_at,
        })
        .collect())
}

fn drain_kept(drain: TopUpDrain) -> Value {
    json!({
        "version": DRAIN_VERSION,
        "running": drain.running,
        "inReview": drain.in_review,
        "unsettled": drain.unsettled,
        "held": drain.held,
        "refunds": drain.refunds,
        "messages": drain.messages,
        "deadlines": drain.deadlines,
        "approvals": drain.approvals,
        "setAside": drain.set_aside,
        "notices": drain.notices,
        "unknown": drain.unknown,
        "startsTopUps": drain.starts_top_ups,
    })
}

impl Store for PgMoney {
    type Work = PgWork;

    async fn admits_top_ups(&self) -> Result<bool, StoreFailed> {
        sqlx::query_scalar("SELECT closed_at IS NULL FROM top_up_admission")
            .fetch_one(self.database.pool())
            .await
            .map_err(failed)
    }

    async fn close_top_ups(&self, by: &str) -> Result<bool, StoreFailed> {
        sqlx::query(
            "UPDATE top_up_admission SET closed_at = now(), closed_by = $1 WHERE closed_at IS NULL",
        )
        .bind(by)
        .execute(self.database.pool())
        .await
        .map(|closed| closed.rows_affected() == 1)
        .map_err(failed)
    }

    async fn begin(&self) -> Result<PgWork, StoreFailed> {
        let transaction = self.database.begin().await.map_err(failed)?;
        Ok(PgWork {
            transaction,
            recharge: self.recharge.clone(),
            steps: self.steps.clone(),
            started_a_recharge: false,
        })
    }

    async fn payouts_without_an_obligation(
        &self,
        at_most: i64,
    ) -> Result<Vec<String>, StoreFailed> {
        sqlx::query_scalar(
            "SELECT entry.entry_key FROM ledger_entry entry \
             WHERE entry.entry_key LIKE 'payout:%' \
               AND NOT EXISTS (SELECT 1 FROM payout_obligation obligation WHERE obligation.entry_key = entry.entry_key) \
               AND NOT EXISTS (SELECT 1 FROM payout_obligation_unproven unproven WHERE unproven.entry_key = entry.entry_key) \
             ORDER BY entry.entry_key LIMIT $1",
        )
        .bind(at_most)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)
    }

    async fn find_change(&self, request_id: &str) -> Result<Option<WalletChange>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        change_by_id(
            &mut connection,
            "SELECT request_id, membership_id, change_type, amount, status FROM wallet_change WHERE request_id = $1",
            request_id,
        )
        .await
    }

    async fn command(
        &self,
        scope: Scope,
        business_id: &str,
    ) -> Result<Option<Recorded>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        Books::command(&mut *connection, scope, business_id).await
    }

    async fn wallets(&self, membership_ids: &[String]) -> Result<Vec<Wallet>, StoreFailed> {
        let numbers = membership_ids
            .iter()
            .map(|membership_id| member_number(membership_id))
            .collect::<Result<Vec<_>, _>>()?;
        let rows = sqlx::query_as::<_, WalletRow>(
            "SELECT member_money_id, membership_id, balance FROM wallet \
             WHERE membership_id = ANY($1) ORDER BY member_money_id",
        )
        .bind(numbers)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)?;
        Ok(rows
            .into_iter()
            .map(|row| Wallet {
                member_money_id: row.member_money_id,
                membership_id: row.membership_id,
                balance: row.balance,
            })
            .collect())
    }

    async fn reviews(
        &self,
        after: Option<(OffsetDateTime, String)>,
        limit: Option<i64>,
    ) -> Result<Vec<Review>, StoreFailed> {
        let (since, key) = after.unzip();
        let rows = sqlx::query_as::<_, ReviewRow>(concat!(
            "SELECT * FROM (",
            to_review!(),
            ") AS waiting \
             WHERE $1::timestamptz IS NULL OR (review_needed_at, row_key) > ($1, $2) \
             ORDER BY review_needed_at, row_key LIMIT $3"
        ))
        .bind(since)
        .bind(key)
        .bind(limit)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)?;
        rows.into_iter()
            .map(|row| {
                Ok(Review {
                    state: ReviewState::named(&row.state).ok_or(StoreFailed)?,
                    deadline_id: row.deadline_id.map(|deadline| deadline.to_string()),
                    request_id: row.request_id,
                    membership_id: row.membership_id,
                    amount: row.amount,
                    review_needed_at: SystemTime::from(row.review_needed_at),
                    attempts: row.review_attempts.unwrap_or_default(),
                    last_error: row.review_error,
                })
            })
            .collect()
    }

    async fn reviews_count(&self) -> Result<i64, StoreFailed> {
        sqlx::query_scalar(concat!(
            "SELECT count(*) FROM (",
            to_review!(),
            ") AS waiting"
        ))
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)
    }

    async fn late_deadlines(
        &self,
        longer_than: Duration,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> Result<(Vec<LateDeadline>, i64), StoreFailed> {
        let pool = self.database.pool();
        let total: i64 = sqlx::query_scalar(concat!(
            "SELECT count(*) FROM outlast_deadline WHERE ",
            late_deadline!()
        ))
        .bind(longer_than.as_secs_f64())
        .fetch_one(pool)
        .await
        .map_err(failed)?;
        let (since, id) = after.unzip();
        let rows: Vec<LateDeadlineRow> = sqlx::query_as(concat!(
            "SELECT id, kind, payload, attempts, last_error, failed_at IS NOT NULL AS failed, \
                    LEAST(first_due_at, due_at) AS since, \
                    extract(epoch FROM now() - LEAST(first_due_at, due_at))::float8 AS late \
             FROM outlast_deadline WHERE (",
            late_deadline!(),
            ") AND ($2::timestamptz IS NULL OR (LEAST(first_due_at, due_at), id) > ($2, $3)) \
             ORDER BY LEAST(first_due_at, due_at), id LIMIT $4"
        ))
        .bind(longer_than.as_secs_f64())
        .bind(since)
        .bind(id)
        .bind(limit)
        .fetch_all(pool)
        .await
        .map_err(failed)?;
        let deadlines = rows
            .into_iter()
            .map(|row| LateDeadline {
                deadline_id: row.id.to_string(),
                request_id: row.payload.as_str().map(str::to_owned),
                kind: row.kind,
                attempts: row.attempts.unsigned_abs(),
                last_error: row.last_error,
                late: Duration::from_secs_f64(row.late.max(0.0)),
                failed: row.failed,
                since: row.since,
            })
            .collect();
        Ok((deadlines, total))
    }

    async fn late_messages(
        &self,
        longer_than: Duration,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> Result<(Vec<LateMessage>, i64), StoreFailed> {
        let pool = self.database.pool();
        let total: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM outlast_outbox \
             WHERE published_at <= now() - make_interval(secs => $1) AND kind <> $2",
        )
        .bind(longer_than.as_secs_f64())
        .bind(ENTRY_POSTED_KIND)
        .fetch_one(pool)
        .await
        .map_err(failed)?;
        let (since, id) = after.unzip();
        let rows: Vec<LateOutboxRow> = sqlx::query_as(
            "SELECT message_id, key, kind, payload, attempts, last_error, published_at, \
                    extract(epoch FROM now() - published_at)::float8 AS waited \
             FROM outlast_outbox \
             WHERE published_at <= now() - make_interval(secs => $1) AND kind <> $2 \
             AND ($3::timestamptz IS NULL OR (published_at, message_id) > ($3, $4)) \
             ORDER BY published_at, message_id LIMIT $5",
        )
        .bind(longer_than.as_secs_f64())
        .bind(ENTRY_POSTED_KIND)
        .bind(since)
        .bind(id)
        .bind(limit)
        .fetch_all(pool)
        .await
        .map_err(failed)?;
        let messages = rows
            .into_iter()
            .map(|row| LateMessage {
                message_id: row.message_id.to_string(),
                request_id: if row.kind == WALLET_RECHARGED {
                    serde_json::from_value::<WalletRecharged>(row.payload)
                        .ok()
                        .map(|recharged| recharged.recharging_request_id)
                } else {
                    Some(row.key)
                },
                kind: row.kind,
                attempts: row.attempts.unsigned_abs(),
                last_error: row.last_error,
                waited: Duration::from_secs_f64(row.waited.max(0.0)),
                since: row.published_at,
            })
            .collect();
        Ok((messages, total))
    }

    async fn set_aside_messages(
        &self,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> Result<(Vec<SetAsideMessage>, i64), StoreFailed> {
        let pool = self.database.pool();
        let total: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM wallet_recharged_set_aside WHERE sent_again_at IS NULL",
        )
        .fetch_one(pool)
        .await
        .map_err(failed)?;
        let (since, id) = after.unzip();
        let rows: Vec<SetAsideRow> = sqlx::query_as(
            "SELECT message_id, request_id, membership_id, attempts, last_error, set_aside_at, \
                    extract(epoch FROM now() - set_aside_at)::float8 AS age \
             FROM wallet_recharged_set_aside WHERE sent_again_at IS NULL \
             AND ($1::timestamptz IS NULL OR (set_aside_at, message_id) > ($1, $2)) \
             ORDER BY set_aside_at, message_id LIMIT $3",
        )
        .bind(since)
        .bind(id)
        .bind(limit)
        .fetch_all(pool)
        .await
        .map_err(failed)?;
        let set_aside = rows
            .into_iter()
            .map(|row| SetAsideMessage {
                message_id: row.message_id.to_string(),
                request_id: row.request_id,
                membership_id: row.membership_id,
                attempts: row.attempts.unsigned_abs(),
                last_error: row.last_error,
                set_aside: Duration::from_secs_f64(row.age.max(0.0)),
                since: row.set_aside_at,
            })
            .collect();
        Ok((set_aside, total))
    }

    async fn top_ups(
        &self,
        membership_id: &str,
        before: Option<(OffsetDateTime, String)>,
        shown: i64,
    ) -> Result<Vec<TopUp>, StoreFailed> {
        let (since, id) = before.unzip();
        let rows = sqlx::query_as::<_, TopUpRow>(
            "SELECT request_id, amount, status, requested_at FROM wallet_change \
             WHERE membership_id = $1 AND change_type = 'INCREASE' AND refunded_request_id IS NULL \
             AND request_id NOT LIKE 'remittance-%' AND status <> 'VOIDED' \
             AND ($2::timestamptz IS NULL OR requested_at < $2 OR (requested_at = $2 AND request_id > $3)) \
             ORDER BY requested_at DESC, request_id LIMIT $4",
        )
        .bind(member_number(membership_id)?)
        .bind(since)
        .bind(id)
        .bind(shown)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)?;
        rows.into_iter()
            .map(|row| {
                let status = ChangeStatus::named(&row.status).ok_or_else(|| {
                    error!(
                        request_id = row.request_id,
                        status = row.status,
                        "A wallet change has a status nobody knows"
                    );
                    StoreFailed
                })?;
                Ok(TopUp {
                    request_id: row.request_id,
                    amount: row.amount,
                    status,
                    requested_at: SystemTime::from(row.requested_at),
                })
            })
            .collect()
    }

    async fn request_id_taken(&self, request_id: &str, caller: &str) -> Result<bool, StoreFailed> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM outlast_saga WHERE kind = $1 AND id = $2) \
             OR (EXISTS (SELECT 1 FROM wallet_change WHERE request_id = $2) \
             AND NOT EXISTS (SELECT 1 FROM ledger_top_up_opened WHERE request_id = $2 AND opened_by = $3))",
        )
        .bind(Recharge::KIND)
        .bind(request_id)
        .bind(caller)
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)
    }

    async fn top_up_drain(&self) -> Result<TopUpDrain, StoreFailed> {
        let mut connection = self.database.pool().acquire().await.map_err(failed)?;
        drain_in(&mut connection).await.map_err(failed)
    }

    async fn retirement(&self) -> Result<RetirementState, StoreFailed> {
        let mut snapshot = self.database.pool().begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *snapshot)
            .await
            .map_err(failed)?;
        let admission_closed_at: Option<OffsetDateTime> =
            sqlx::query_scalar("SELECT closed_at FROM top_up_admission")
                .fetch_one(&mut *snapshot)
                .await
                .map_err(failed)?;
        let record = retirement_in(&mut snapshot).await?;
        let drain = drain_in(&mut snapshot).await.map_err(failed)?;
        Ok(RetirementState {
            admission_closed_at,
            record,
            drain,
        })
    }

    async fn legacy_notices(&self) -> Result<LegacyNotices, StoreFailed> {
        let mut connection = self.database.pool().acquire().await.map_err(failed)?;
        Ok(LegacyNotices::of(legacy_notices_in(&mut connection).await?))
    }

    async fn request_id_records(
        &self,
        asked: RecordsAsked<'_>,
    ) -> Result<Vec<RequestIdRecords>, StoreFailed> {
        let mut snapshot = self.database.pool().begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *snapshot)
            .await
            .map_err(failed)?;
        let scopes: Vec<String> = sqlx::query_scalar(
            "WITH RECURSIVE kept (scope) AS ( \
             SELECT min(scope) FROM ledger_command \
             UNION ALL SELECT (SELECT min(scope) FROM ledger_command WHERE scope > kept.scope) \
             FROM kept WHERE kept.scope IS NOT NULL) \
             SELECT scope FROM kept WHERE scope IS NOT NULL",
        )
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
        let unknown_scopes: Vec<&str> = scopes
            .iter()
            .map(String::as_str)
            .filter(|scope| Scope::named(scope).is_none())
            .collect();
        let ids: Vec<String> = match asked {
            RecordsAsked::Of(request_id) => vec![request_id.to_owned()],
            RecordsAsked::After(after, read) => sqlx::query_scalar(
                "SELECT request_id FROM ( \
                 (SELECT request_id FROM wallet_change WHERE ($1::text IS NULL OR request_id > $1) \
                 ORDER BY request_id LIMIT $2) \
                 UNION (SELECT business_id FROM ledger_command WHERE scope = $3 \
                 AND ($1::text IS NULL OR business_id > $1) ORDER BY business_id LIMIT $2) \
                 UNION (SELECT business_id FROM ledger_command WHERE scope = ANY($8) \
                 AND ($1::text IS NULL OR business_id > $1) ORDER BY business_id LIMIT $2) \
                 UNION (SELECT request_id FROM ledger_top_up_opened WHERE ($1::text IS NULL OR request_id > $1) \
                 ORDER BY request_id LIMIT $2) \
                 UNION (SELECT id FROM outlast_saga WHERE kind = $4 AND ($1::text IS NULL OR id > $1) \
                 ORDER BY id LIMIT $2) \
                 UNION (SELECT DISTINCT account_owner FROM ledger_line WHERE account_type = $5 \
                 AND ($1::text IS NULL OR account_owner > $1) ORDER BY account_owner LIMIT $2) \
                 UNION (SELECT DISTINCT wallet.entry_key FROM ledger_line wallet WHERE wallet.account_type = $6 \
                 AND NOT wallet.entry_key LIKE ANY($9) \
                 AND ($1::text IS NULL OR wallet.entry_key > $1) \
                 AND EXISTS (SELECT 1 FROM ledger_line bank WHERE bank.entry_key = wallet.entry_key \
                 AND bank.account_type = $7) ORDER BY wallet.entry_key LIMIT $2) \
                 ) candidate (request_id) ORDER BY request_id LIMIT $2",
            )
            .bind(after)
            .bind(read)
            .bind(Scope::Change.name())
            .bind(Recharge::KIND)
            .bind(AccountType::RechargeSuspense.name())
            .bind(AccountType::Wallet.name())
            .bind(AccountType::Bank.name())
            .bind(&unknown_scopes)
            .bind(
                KEY_PREFIXES_OF_THE_LEDGER
                    .iter()
                    .map(|prefix| format!("{prefix}%"))
                    .collect::<Vec<_>>(),
            )
            .fetch_all(&mut *snapshot)
            .await
            .map_err(failed)?,
        };
        let mut found: Vec<RequestIdRecords> =
            ids.iter().map(|id| RequestIdRecords::none(id)).collect();
        if ids.is_empty() {
            return Ok(found);
        }
        let place: HashMap<String, usize> = ids
            .iter()
            .enumerate()
            .map(|(place, id)| (id.clone(), place))
            .collect();
        let of = |id: &str| place.get(id).copied();
        let changes: Vec<KeptChangeRow> = sqlx::query_as(
            "SELECT request_id, membership_id::text AS membership_id, change_type, amount, status, requested_at, \
             refunded_request_id IS NOT NULL AS refunds_another, review_needed_at IS NOT NULL AS review_needed \
             FROM wallet_change WHERE request_id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
        for row in changes {
            if let Some(place) = of(&row.request_id) {
                found[place].change = Some(ChangeKept {
                    membership_id: row.membership_id,
                    change_type: row.change_type,
                    amount: row.amount,
                    status: row.status,
                    refunds_another: row.refunds_another,
                    requested_at: SystemTime::from(row.requested_at),
                    review_needed: row.review_needed,
                });
            }
        }
        let opened: Vec<(String, String)> = sqlx::query_as(
            "SELECT request_id, opened_by FROM ledger_top_up_opened WHERE request_id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
        for (request_id, opened_by) in opened {
            if let Some(place) = of(&request_id) {
                found[place].opened_by = Some(opened_by);
            }
        }
        let commands: Vec<KeptCommandRow> = sqlx::query_as(
            "SELECT scope, business_id, operation, fingerprint, fingerprint_version, result \
             FROM ledger_command WHERE scope = ANY($2) AND business_id = ANY($1) ORDER BY business_id, scope",
        )
        .bind(&ids)
        .bind(&scopes)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
        for row in commands {
            if let Some(place) = of(&row.business_id) {
                found[place].commands.push(CommandKept {
                    scope: row.scope,
                    operation: row.operation,
                    recorded: Recorded {
                        fingerprint: row.fingerprint,
                        fingerprint_version: row.fingerprint_version,
                        result: row.result,
                    },
                });
            }
        }
        let sagas: Vec<(String, bool)> = sqlx::query_as(
            "SELECT id, ended_at IS NULL FROM outlast_saga WHERE kind = $2 AND id = ANY($1)",
        )
        .bind(&ids)
        .bind(Recharge::KIND)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
        for (request_id, running) in sagas {
            if let Some(place) = of(&request_id) {
                found[place].saga_running = Some(running);
            }
        }
        let lines: Vec<(String, String, String, i64)> = sqlx::query_as(
            "SELECT entry_key, account_type, account_owner, amount FROM ledger_line \
             WHERE entry_key = ANY($1) ORDER BY line_id",
        )
        .bind(&ids)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
        let holds: Vec<String> = lines
            .iter()
            .filter(|(entry_key, account_type, account_owner, _)| {
                account_type == AccountType::RechargeSuspense.name()
                    && holds_the_recharge_of(entry_key, account_owner)
            })
            .map(|(entry_key, ..)| entry_key.clone())
            .collect();
        for (entry_key, account_type, account_owner, amount) in lines {
            if holds.contains(&entry_key) {
                continue;
            }
            if let Some(place) = of(&entry_key) {
                found[place].lines.push(LineKept {
                    account_type,
                    account_owner,
                    amount,
                });
            }
        }
        let suspense: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT account_owner, entry_key, amount FROM ledger_line \
             WHERE account_type = $2 AND account_owner = ANY($1) ORDER BY line_id",
        )
        .bind(&ids)
        .bind(AccountType::RechargeSuspense.name())
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
        for (account_owner, entry_key, amount) in suspense {
            if let Some(place) = of(&account_owner) {
                found[place]
                    .suspense
                    .push(SuspenseKept { entry_key, amount });
            }
        }
        snapshot.commit().await.map_err(failed)?;
        Ok(found)
    }

    async fn top_ups_opened_by(
        &self,
        caller: &str,
        after: Option<&str>,
        only: Option<&str>,
        shown: i64,
    ) -> Result<Vec<OpenedTopUp>, StoreFailed> {
        let rows: Vec<OpenedTopUpRow> = sqlx::query_as(
            "SELECT change.request_id, change.membership_id, change.change_type, change.amount, change.status, \
             coalesce((SELECT abs(sum(line.amount)) FROM ledger_line line \
                 WHERE line.entry_key = change.request_id AND line.account_type = 'WALLET'), 0)::bigint AS credited, \
             coalesce((SELECT abs(sum(line.amount)) FROM ledger_line line \
                 WHERE line.account_type = 'RECHARGE_SUSPENSE' AND line.account_owner = change.request_id), 0)::bigint AS held \
             FROM ledger_top_up_opened opened JOIN wallet_change change ON change.request_id = opened.request_id \
             WHERE opened.opened_by = $1 AND ($2::text IS NULL OR opened.request_id > $2) \
             AND ($3::text IS NULL OR opened.request_id = $3) \
             ORDER BY opened.request_id LIMIT $4",
        )
        .bind(caller)
        .bind(after)
        .bind(only)
        .bind(shown)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)?;
        rows.into_iter()
            .map(|row| {
                Ok(OpenedTopUp {
                    change: WalletChange {
                        request_id: row.request_id,
                        membership_id: row.membership_id.to_string(),
                        change_type: ChangeType::named(&row.change_type).ok_or(StoreFailed)?,
                        amount: row.amount,
                        status: ChangeStatus::named(&row.status).ok_or(StoreFailed)?,
                    },
                    credited: row.credited,
                    held: row.held,
                })
            })
            .collect()
    }

    async fn review_evidence(
        &self,
        request_id: &str,
    ) -> Result<Option<ReviewEvidence>, StoreFailed> {
        let mut snapshot = self.database.pool().begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *snapshot)
            .await
            .map_err(failed)?;
        let Some(change) = snapshot.find(request_id).await? else {
            return Ok(None);
        };
        let (review_needed_at, attempts, last_error, opened_by): (
            Option<OffsetDateTime>,
            Option<i32>,
            Option<String>,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT change.review_needed_at, change.review_attempts, change.review_error, \
             (SELECT opened.opened_by FROM ledger_top_up_opened opened WHERE opened.request_id = change.request_id) \
             FROM wallet_change change WHERE change.request_id = $1",
        )
        .bind(request_id)
        .fetch_one(&mut *snapshot)
        .await
        .map_err(failed)?;
        let actions: Vec<ReviewActionRow> = sqlx::query_as(
            "SELECT action, outcome, observed, staff, reason_code, reference, reason, acted_at \
             FROM review_action WHERE request_id = $1 ORDER BY action_id",
        )
        .bind(request_id)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
        let entries: Vec<(String, OffsetDateTime)> = sqlx::query_as(
            "SELECT entry_key, recorded_at FROM ledger_entry WHERE entry_key IN \
             ($1, 'held:' || $1, 'released:' || $1, $1 || '-held', $1 || '-released') \
             ORDER BY recorded_at, entry_key",
        )
        .bind(request_id)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
        Ok(Some(ReviewEvidence {
            change,
            review_needed_at: review_needed_at.map(SystemTime::from),
            attempts: attempts.unwrap_or(0),
            last_error,
            opened_by,
            actions: actions
                .into_iter()
                .map(|row| ReviewActionKept {
                    action: row.action,
                    outcome: row.outcome,
                    observed: row.observed,
                    staff: row.staff,
                    reason_code: row.reason_code,
                    reference: row.reference,
                    reason: row.reason,
                    acted_at: row.acted_at.into(),
                })
                .collect(),
            entries: entries
                .into_iter()
                .map(|(key, at)| (key, at.into()))
                .collect(),
        }))
    }

    async fn old_top_ups(
        &self,
        asked: &OldTopUpsAsked,
        shown: i64,
    ) -> Result<Vec<OldTopUp>, StoreFailed> {
        let (after, only, member) = match asked {
            OldTopUpsAsked::After(after) => (after.as_deref(), None, None),
            OldTopUpsAsked::Only(request_id) => (None, Some(request_id.as_str()), None),
            OldTopUpsAsked::OfMember { member, after } => (after.as_deref(), None, Some(*member)),
        };
        let rows = sqlx::query_as::<_, OldTopUpRow>(
            "SELECT change.request_id, change.membership_id, change.amount, change.status, change.requested_at, \
             EXISTS (SELECT 1 FROM outlast_saga saga WHERE saga.kind = $1 AND saga.id = change.request_id AND saga.ended_at IS NULL) AS running, \
             (change.status IN ('ROLLBACK_UNCONFIRMED', 'CHARGE_REFUSED_BUT_MOVED') AND change.review_needed_at IS NOT NULL) AS in_review \
             FROM wallet_change change \
             WHERE change.change_type = 'INCREASE' AND change.refunded_request_id IS NULL \
             AND change.request_id NOT LIKE 'remittance-%' AND change.status <> 'VOIDED' \
             AND NOT EXISTS (SELECT 1 FROM ledger_top_up_opened opened WHERE opened.request_id = change.request_id) \
             AND ($2::text IS NULL OR change.request_id > $2) AND ($3::text IS NULL OR change.request_id = $3) \
             AND ($5::bigint IS NULL OR change.membership_id = $5) \
             ORDER BY change.request_id LIMIT $4",
        )
        .bind(Recharge::KIND)
        .bind(after)
        .bind(only)
        .bind(shown)
        .bind(member)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)?;
        rows.into_iter()
            .map(|row| {
                let status = ChangeStatus::named(&row.status).ok_or_else(|| {
                    error!(
                        request_id = row.request_id,
                        status = row.status,
                        "A wallet change has a status nobody knows"
                    );
                    StoreFailed
                })?;
                Ok(OldTopUp {
                    request_id: row.request_id,
                    membership_id: row.membership_id.to_string(),
                    amount: row.amount,
                    status,
                    requested_at: SystemTime::from(row.requested_at),
                    running: row.running,
                    in_review: row.in_review,
                })
            })
            .collect()
    }

    async fn merchant_ledgers(
        &self,
        page: &MerchantLedgerPage,
    ) -> Result<MerchantLedgers, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let fee_revenue: i64 = sqlx::query_scalar(concat!(
            "SELECT coalesce(-sum(line.amount), 0)::bigint FROM ledger_line line \
             JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
             WHERE line.account_type = 'FEE_REVENUE' AND ",
            counted!()
        ))
        .bind(page.up_to)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let mut merchants = sqlx::query_as::<_, MerchantLedgerRow>(concat!(
            "WITH counted AS ( \
                 SELECT line.account_type, line.account_owner, line.entry_key, line.amount \
                 FROM ledger_line line JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
                 WHERE line.account_type IN ('MERCHANT_PAYABLES', 'MERCHANT_RECEIVABLES', 'BANK_TRANSFER_CLEARING') AND ",
            counted!(),
            " ), merchants AS ( \
                 SELECT account_owner AS merchant_id, -sum(amount) AS payables FROM counted \
                 WHERE account_type = 'MERCHANT_PAYABLES' AND ($2::text IS NULL OR account_owner > $2) \
                 GROUP BY account_owner ORDER BY account_owner LIMIT $3 \
             ), payouts AS ( \
                 SELECT entry_key AS payout_key, account_owner AS merchant_id \
                 FROM counted WHERE account_type = 'MERCHANT_PAYABLES' AND entry_key LIKE 'payout:%' \
                   AND account_owner IN (SELECT merchant_id FROM merchants) \
                 GROUP BY entry_key, account_owner \
             ), sent AS ( \
                 SELECT entry_key AS payout_key, -sum(amount) AS recorded FROM counted \
                 WHERE account_type = 'BANK_TRANSFER_CLEARING' AND account_owner = entry_key \
                   AND entry_key IN (SELECT payout_key FROM payouts) \
                 GROUP BY entry_key \
             ), clearing AS ( \
                 SELECT account_owner AS payout_key, -sum(amount) AS open FROM counted \
                 WHERE account_type = 'BANK_TRANSFER_CLEARING' \
                   AND account_owner IN (SELECT payout_key FROM payouts) \
                 GROUP BY account_owner \
             ), paid_out AS ( \
                 SELECT payouts.merchant_id, sum(coalesce(clearing.open, 0)) AS open, \
                        sum(coalesce(sent.recorded, 0) - coalesce(clearing.open, 0)) AS confirmed \
                 FROM payouts LEFT JOIN clearing ON clearing.payout_key = payouts.payout_key \
                 LEFT JOIN sent ON sent.payout_key = payouts.payout_key \
                 GROUP BY payouts.merchant_id \
             ), refunded AS ( \
                 SELECT account_owner AS merchant_id, count(DISTINCT entry_key) AS refunds FROM counted \
                 WHERE account_type IN ('MERCHANT_PAYABLES', 'MERCHANT_RECEIVABLES') AND entry_key LIKE 'refund:%' \
                   AND account_owner IN (SELECT merchant_id FROM merchants) \
                 GROUP BY account_owner \
             ), owed AS ( \
                 SELECT account_owner AS merchant_id, sum(amount) AS receivable FROM counted \
                 WHERE account_type = 'MERCHANT_RECEIVABLES' \
                   AND account_owner IN (SELECT merchant_id FROM merchants) \
                 GROUP BY account_owner \
             ) \
             SELECT merchants.merchant_id, merchants.payables::bigint AS payables, \
                    coalesce(paid_out.open, 0)::bigint AS open_payouts, \
                    coalesce(paid_out.confirmed, 0)::bigint AS confirmed_payouts, \
                    coalesce(refunded.refunds, 0)::bigint AS refunds, \
                    coalesce(owed.receivable, 0)::bigint AS receivable \
             FROM merchants LEFT JOIN paid_out ON paid_out.merchant_id = merchants.merchant_id \
             LEFT JOIN refunded ON refunded.merchant_id = merchants.merchant_id \
             LEFT JOIN owed ON owed.merchant_id = merchants.merchant_id \
             ORDER BY merchants.merchant_id"
        ))
        .bind(page.up_to)
        .bind(&page.after)
        .bind(page.size + 1)
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        let more = merchants.len() > usize::try_from(page.size).unwrap_or(usize::MAX);
        merchants.truncate(usize::try_from(page.size).unwrap_or(usize::MAX));
        let next_after = more
            .then(|| merchants.last().map(|row| row.merchant_id.clone()))
            .flatten();
        Ok(MerchantLedgers {
            fee_revenue,
            merchants: merchants
                .into_iter()
                .map(|row| MerchantLedger {
                    merchant_id: row.merchant_id,
                    payables: row.payables,
                    open_payouts: row.open_payouts,
                    confirmed_payouts: row.confirmed_payouts,
                    refunds: row.refunds,
                    receivable: row.receivable,
                })
                .collect(),
            next_after,
        })
    }

    async fn wallets_not_matching_events(
        &self,
        after: Option<i64>,
        shown: i64,
    ) -> Result<WalletEventMismatches, StoreFailed> {
        let pool = self.database.pool();
        let not_matching_the_wallet = sqlx::query_scalar(WALLETS_NOT_MATCHING_EVENTS)
            .fetch_one(pool)
            .await
            .map_err(failed)?;
        let not_matching_the_journal_count = sqlx::query_scalar(concat!(
            events_not_matching_the_journal!(),
            "SELECT count(*) FROM mismatched"
        ))
        .fetch_one(pool)
        .await
        .map_err(failed)?;
        let rows: Vec<(i64, i64, i64)> = sqlx::query_as(concat!(
            events_not_matching_the_journal!(),
            "SELECT membership_id, event_balance, journal_balance FROM mismatched \
             WHERE $1::bigint IS NULL OR membership_id > $1 ORDER BY membership_id LIMIT $2"
        ))
        .bind(after)
        .bind(shown)
        .fetch_all(pool)
        .await
        .map_err(failed)?;
        Ok(WalletEventMismatches {
            not_matching_the_wallet,
            not_matching_the_journal_count,
            not_matching_the_journal: rows
                .into_iter()
                .map(
                    |(membership_id, event_balance, journal_balance)| EventsAndJournal {
                        membership_id: membership_id.to_string(),
                        event_balance,
                        journal_balance,
                    },
                )
                .collect(),
        })
    }
}

impl Work for PgWork {
    type Books = PgConnection;

    fn books(&mut self) -> &mut PgConnection {
        &mut self.transaction
    }

    async fn start_recharge(
        &mut self,
        recharge: &WalletChange,
        account: &RegisteredAccount,
    ) -> Result<(), StoreFailed> {
        self.recharge
            .start(&mut self.transaction, RechargeOrder::of(recharge, account))
            .await
            .map_err(|failure| {
                error!(error = %failure, "The recharge saga could not start");
                StoreFailed
            })?;
        self.started_a_recharge = true;
        Ok(())
    }

    async fn run_deadline_again(
        &mut self,
        deadline_id: &str,
    ) -> Result<DeadlineRunAgain, StoreFailed> {
        let Ok(id) = Uuid::parse_str(deadline_id) else {
            return Ok(DeadlineRunAgain::NotFailed);
        };
        let payload: Option<Value> = sqlx::query_scalar(
            "SELECT payload FROM outlast_deadline \
             WHERE id = $1 AND failed_at IS NOT NULL FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *self.transaction)
        .await
        .map_err(failed)?;
        let Some(payload) = payload else {
            return Ok(DeadlineRunAgain::NotFailed);
        };
        let Some(request_id) = payload.as_str() else {
            return Ok(DeadlineRunAgain::NamesNoTopUp);
        };
        Ok(
            if outlast::deadline::run_again(&mut *self.transaction, DeadlineId(id))
                .await
                .map_err(failed)?
            {
                DeadlineRunAgain::Scheduled {
                    request_id: request_id.to_owned(),
                }
            } else {
                DeadlineRunAgain::NotFailed
            },
        )
    }

    async fn cancel_message(&mut self, message_id: &str) -> Result<MessageCancelled, StoreFailed> {
        let Ok(id) = Uuid::parse_str(message_id) else {
            return Ok(MessageCancelled::NotWaiting);
        };
        let waiting: Option<(String, String, bool)> = sqlx::query_as(
            "SELECT key, kind, lease_until IS NOT NULL AND lease_until > now() \
             FROM outlast_outbox WHERE message_id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *self.transaction)
        .await
        .map_err(failed)?;
        let Some((request_id, kind, being_sent)) = waiting else {
            return Ok(MessageCancelled::NotWaiting);
        };
        if ![CHECK_MEMBERSHIP, CHECK_ACCOUNT, CHARGE, ROLL_BACK].contains(&kind.as_str()) {
            return Ok(MessageCancelled::NoCall);
        }
        if being_sent {
            return Ok(MessageCancelled::BeingSent);
        }
        let ends_without_the_call: Option<bool> = sqlx::query_scalar(
            "SELECT saga.ended_at IS NOT NULL OR EXISTS ( \
                 SELECT 1 FROM outlast_deadline deadline WHERE deadline.id = saga.deadline_id) \
             FROM outlast_saga saga WHERE saga.kind = $1 AND saga.id = $2 FOR UPDATE OF saga",
        )
        .bind(Recharge::KIND)
        .bind(&request_id)
        .fetch_optional(&mut *self.transaction)
        .await
        .map_err(failed)?;
        if ends_without_the_call != Some(true) {
            return Ok(MessageCancelled::TopUpHasNoDeadline);
        }
        Ok(
            if outlast::outbox::cancel(&mut *self.transaction, id)
                .await
                .map_err(failed)?
            {
                MessageCancelled::Cancelled { request_id, kind }
            } else {
                MessageCancelled::BeingSent
            },
        )
    }

    async fn set_message_aside(
        &mut self,
        message_id: &str,
    ) -> Result<MessageSetAside, StoreFailed> {
        let Ok(id) = Uuid::parse_str(message_id) else {
            return Ok(MessageSetAside::NotWaiting);
        };
        let waiting: Option<(String, Value, i32, Option<String>, bool)> = sqlx::query_as(
            "SELECT kind, payload, attempts, last_error, \
                    lease_until IS NOT NULL AND lease_until > now() \
             FROM outlast_outbox WHERE message_id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *self.transaction)
        .await
        .map_err(failed)?;
        let Some((kind, payload, attempts, last_error, being_sent)) = waiting else {
            return Ok(MessageSetAside::NotWaiting);
        };
        if kind != WALLET_RECHARGED {
            return Ok(MessageSetAside::NoNotice);
        }
        if being_sent {
            return Ok(MessageSetAside::BeingSent);
        }
        let Ok(recharged) = serde_json::from_value::<WalletRecharged>(payload.clone()) else {
            return Ok(MessageSetAside::NoNotice);
        };
        let first_published_as = recharged
            .message_id
            .as_deref()
            .and_then(|carried| Uuid::parse_str(carried).ok())
            .unwrap_or(id);
        sqlx::query(
            "INSERT INTO wallet_recharged_set_aside \
                 (message_id, request_id, membership_id, payload, attempts, last_error) \
             VALUES ($1, $2, $3, $4, $5, $6) \
             ON CONFLICT (message_id) DO UPDATE SET attempts = excluded.attempts, \
                 last_error = excluded.last_error, set_aside_at = now(), sent_again_at = NULL",
        )
        .bind(first_published_as)
        .bind(&recharged.recharging_request_id)
        .bind(&recharged.membership_id)
        .bind(&payload)
        .bind(attempts)
        .bind(&last_error)
        .execute(&mut *self.transaction)
        .await
        .map_err(failed)?;
        Ok(
            if outlast::outbox::cancel(&mut *self.transaction, id)
                .await
                .map_err(failed)?
            {
                MessageSetAside::SetAside(MessageNamed {
                    message_id: first_published_as.to_string(),
                    request_id: recharged.recharging_request_id,
                })
            } else {
                MessageSetAside::BeingSent
            },
        )
    }

    async fn send_message_again(
        &mut self,
        message_id: &str,
    ) -> Result<MessageSentAgain, StoreFailed> {
        let Ok(id) = Uuid::parse_str(message_id) else {
            return Ok(MessageSentAgain::NotSetAside);
        };
        let set_aside: Option<(Json<WalletRecharged>,)> = sqlx::query_as(
            "UPDATE wallet_recharged_set_aside SET sent_again_at = now() \
             WHERE message_id = $1 AND sent_again_at IS NULL RETURNING payload",
        )
        .bind(id)
        .fetch_optional(&mut *self.transaction)
        .await
        .map_err(failed)?;
        let Some((Json(recharged),)) = set_aside else {
            return Ok(MessageSentAgain::NotSetAside);
        };
        let recharged = WalletRecharged {
            message_id: Some(id.to_string()),
            ..recharged
        };
        outlast::outbox::publish(
            &mut *self.transaction,
            &key_of_the_notices(&recharged.membership_id),
            WALLET_RECHARGED,
            &recharged,
        )
        .await
        .map_err(failed)?;
        Ok(MessageSentAgain::Waiting(MessageNamed {
            message_id: id.to_string(),
            request_id: recharged.recharging_request_id,
        }))
    }

    async fn commit(self) -> Result<(), StoreFailed> {
        failpoint!(self.recharge, MONEY_BEFORE_COMMIT);
        self.transaction.commit().await.map_err(failed)?;
        failpoint!(self.recharge, MONEY_AFTER_COMMIT);
        if self.started_a_recharge
            && let Some(steps) = &self.steps
        {
            steps.wake();
        }
        Ok(())
    }
}

async fn change_by_id(
    connection: &mut PgConnection,
    sql: &'static str,
    request_id: &str,
) -> Result<Option<WalletChange>, StoreFailed> {
    sqlx::query_as::<_, ChangeRow>(sql)
        .bind(request_id)
        .fetch_optional(connection)
        .await
        .map_err(failed)?
        .map(WalletChange::try_from)
        .transpose()
}

impl Books for PgConnection {
    async fn claim(&mut self, change: &WalletChange) -> Result<Option<WalletChange>, StoreFailed> {
        let claimed = sqlx::query(
            "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
             VALUES ($1, $2, $3, $4, $5, now()) ON CONFLICT (request_id) DO NOTHING",
        )
        .bind(&change.request_id)
        .bind(member_number(&change.membership_id)?)
        .bind(change.change_type.name())
        .bind(change.amount)
        .bind(change.status.name())
        .execute(&mut *self)
        .await
        .map_err(failed)?
        .rows_affected();
        if claimed == 1 {
            return Ok(None);
        }
        change_by_id(
            self,
            "SELECT request_id, membership_id, change_type, amount, status FROM wallet_change WHERE request_id = $1",
            &change.request_id,
        )
        .await
    }

    async fn find_for_update(
        &mut self,
        request_id: &str,
    ) -> Result<Option<WalletChange>, StoreFailed> {
        change_by_id(
            self,
            "SELECT request_id, membership_id, change_type, amount, status FROM wallet_change WHERE request_id = $1 FOR UPDATE",
            request_id,
        )
        .await
    }

    async fn command(
        &mut self,
        scope: Scope,
        business_id: &str,
    ) -> Result<Option<Recorded>, StoreFailed> {
        let row = sqlx::query(
            "SELECT fingerprint, fingerprint_version, result FROM ledger_command \
             WHERE scope = $1 AND business_id = $2",
        )
        .bind(scope.name())
        .bind(business_id)
        .fetch_optional(&mut *self)
        .await
        .map_err(failed)?;
        Ok(row.map(|row| Recorded {
            fingerprint: row.get("fingerprint"),
            fingerprint_version: row.get("fingerprint_version"),
            result: row.get("result"),
        }))
    }

    async fn record_command(
        &mut self,
        command: &Command,
        result: &str,
        entry_keys: &[&str],
    ) -> Result<(), StoreFailed> {
        sqlx::query(
            "INSERT INTO ledger_command \
             (scope, business_id, operation, caller, fingerprint, fingerprint_version, result, entry_keys, checked) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             ON CONFLICT (scope, business_id) DO UPDATE SET result = EXCLUDED.result, result_at = now(), \
             entry_keys = ledger_command.entry_keys || ARRAY(SELECT key FROM unnest($8::text[]) AS key \
             WHERE key <> ALL (ledger_command.entry_keys)) \
             WHERE ledger_command.fingerprint = EXCLUDED.fingerprint \
             AND ledger_command.fingerprint_version = EXCLUDED.fingerprint_version",
        )
        .bind(command.operation().scope().name())
        .bind(command.business_id())
        .bind(command.operation().name())
        .bind(command.caller())
        .bind(command.fingerprint())
        .bind(FINGERPRINT_VERSION)
        .bind(result)
        .bind(entry_keys)
        .bind(command.checked().map(Json))
        .execute(&mut *self)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn settle(
        &mut self,
        request_id: &str,
        status: ChangeStatus,
    ) -> Result<WalletChange, StoreFailed> {
        sqlx::query_as::<_, ChangeRow>(
            "UPDATE wallet_change SET status = $2 WHERE request_id = $1 \
             RETURNING request_id, membership_id, change_type, amount, status",
        )
        .bind(request_id)
        .bind(status.name())
        .fetch_one(&mut *self)
        .await
        .map_err(failed)?
        .try_into()
    }

    async fn admits_top_ups_until_the_commit(&mut self) -> Result<bool, StoreFailed> {
        sqlx::query_scalar("SELECT closed_at IS NULL FROM top_up_admission FOR SHARE")
            .fetch_one(&mut *self)
            .await
            .map_err(failed)
    }

    async fn retired_until_the_commit(&mut self) -> Result<bool, StoreFailed> {
        retired_until_the_commit(self).await.map_err(failed)
    }

    async fn admission_closed_at_for_good(
        &mut self,
    ) -> Result<Option<OffsetDateTime>, StoreFailed> {
        sqlx::query_scalar("SELECT closed_at FROM top_up_admission FOR UPDATE")
            .fetch_one(&mut *self)
            .await
            .map_err(failed)
    }

    async fn kept_retirement(&mut self) -> Result<Option<Retirement>, StoreFailed> {
        retirement_in(self).await
    }

    async fn top_up_drain(&mut self) -> Result<TopUpDrain, StoreFailed> {
        drain_in(self).await.map_err(failed)
    }

    async fn legacy_notices(&mut self) -> Result<Vec<LegacyNotice>, StoreFailed> {
        legacy_notices_in(self).await
    }

    async fn legacy_top_ups(&mut self) -> Result<i64, StoreFailed> {
        sqlx::query_scalar(
            "SELECT count(*) FROM wallet_change change WHERE change.change_type = 'INCREASE' \
             AND change.refunded_request_id IS NULL AND change.request_id NOT LIKE 'remittance-%' \
             AND NOT EXISTS (SELECT 1 FROM ledger_top_up_opened opened WHERE opened.request_id = change.request_id)",
        )
        .fetch_one(&mut *self)
        .await
        .map_err(failed)
    }

    async fn record_retirement(
        &mut self,
        retirement: &NewRetirement<'_>,
    ) -> Result<Retirement, StoreFailed> {
        let asked = retirement.asked;
        let row: RetirementRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "INSERT INTO top_up_retirement (retirement_id, method, drain_version, admission_closed_at, certified_by, \
             reason_code, reason_note, reason_reference, drain, legacy_top_ups, notices_expected, notice_set_digest, \
             notice_evidence_digest, notice_evidence_reference) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) RETURNING {RETIREMENT_COLUMNS}"
        )))
        .bind(retirement.retirement_id)
        .bind(retirement.method.name())
        .bind(i32::try_from(DRAIN_VERSION).unwrap_or(i32::MAX))
        .bind(retirement.admission_closed_at)
        .bind(&asked.reason.staff)
        .bind(asked.reason.code.name())
        .bind(&asked.reason.note)
        .bind(asked.reason.reference.as_deref())
        .bind(drain_kept(retirement.drain))
        .bind(retirement.legacy_top_ups)
        .bind(asked.notices_expected)
        .bind(&asked.notice_set_digest)
        .bind(&asked.notice_evidence_digest)
        .bind(&asked.notice_evidence_reference)
        .fetch_one(&mut *self)
        .await
        .map_err(failed)?;
        row.try_into()
    }

    async fn need_review(
        &mut self,
        request_id: &str,
        attempts: u32,
        error: &str,
    ) -> Result<(), StoreFailed> {
        sqlx::query(
            "UPDATE wallet_change SET review_needed_at = now(), review_attempts = $2, review_error = $3 \
             WHERE request_id = $1 AND status IN ('ROLLBACK_UNCONFIRMED', 'CHARGE_REFUSED_BUT_MOVED') \
             AND review_needed_at IS NULL",
        )
        .bind(request_id)
        .bind(i32::try_from(attempts).unwrap_or(i32::MAX))
        .bind(error)
        .execute(&mut *self)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn find(&mut self, request_id: &str) -> Result<Option<WalletChange>, StoreFailed> {
        change_by_id(
            self,
            "SELECT request_id, membership_id, change_type, amount, status FROM wallet_change WHERE request_id = $1",
            request_id,
        )
        .await
    }

    async fn run_by_the_saga(&mut self, request_id: &str) -> Result<bool, StoreFailed> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM outlast_saga WHERE kind = $1 AND id = $2)")
            .bind(Recharge::KIND)
            .bind(request_id)
            .fetch_one(&mut *self)
            .await
            .map_err(failed)
    }

    async fn opened_by(&mut self, request_id: &str) -> Result<Option<String>, StoreFailed> {
        sqlx::query_scalar("SELECT opened_by FROM ledger_top_up_opened WHERE request_id = $1")
            .bind(request_id)
            .fetch_optional(&mut *self)
            .await
            .map_err(failed)
    }

    async fn note_opened(&mut self, request_id: &str, caller: &str) -> Result<(), StoreFailed> {
        sqlx::query(
            "INSERT INTO ledger_top_up_opened (request_id, opened_by) VALUES ($1, $2) \
             ON CONFLICT (request_id) DO NOTHING",
        )
        .bind(request_id)
        .bind(caller)
        .execute(&mut *self)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn in_review(&mut self, request_id: &str) -> Result<bool, StoreFailed> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM wallet_change WHERE request_id = $1 \
             AND status IN ('ROLLBACK_UNCONFIRMED', 'CHARGE_REFUSED_BUT_MOVED') \
             AND review_needed_at IS NOT NULL)",
        )
        .bind(request_id)
        .fetch_one(&mut *self)
        .await
        .map_err(failed)
    }

    async fn note_review(&mut self, request_id: &str, error: &str) -> Result<(), StoreFailed> {
        sqlx::query(
            "UPDATE wallet_change SET review_attempts = coalesce(review_attempts, 0) + 1, \
             review_error = $2 WHERE request_id = $1",
        )
        .bind(request_id)
        .bind(error)
        .execute(&mut *self)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn audit(&mut self, action: &ReviewAction) -> Result<(), StoreFailed> {
        kept(self, action, None).await
    }

    async fn audit_refund(
        &mut self,
        action: &ReviewAction,
        observed: RefundObserved,
    ) -> Result<(), StoreFailed> {
        kept(self, action, Some(observed)).await
    }

    async fn refund_observed(
        &mut self,
        request_id: &str,
    ) -> Result<Vec<RefundObserved>, StoreFailed> {
        let rows: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT outcome, observed FROM review_action \
             WHERE request_id = $1 AND action = 'ASK_AGAIN' ORDER BY action_id",
        )
        .bind(request_id)
        .fetch_all(&mut *self)
        .await
        .map_err(failed)?;
        Ok(rows
            .into_iter()
            .map(|(outcome, observed)| match observed {
                Some(observed) => RefundObserved::kept(&observed),
                None => RefundObserved::kept_by_money_service_without_evidence(&outcome),
            })
            .collect())
    }

    async fn settle_refund(
        &mut self,
        request_id: &str,
        refunded_request_id: &str,
    ) -> Result<WalletChange, StoreFailed> {
        sqlx::query_as::<_, ChangeRow>(
            "UPDATE wallet_change SET status = 'SUCCEEDED', refunded_request_id = $2 \
             WHERE request_id = $1 RETURNING request_id, membership_id, change_type, amount, status",
        )
        .bind(request_id)
        .bind(refunded_request_id)
        .fetch_one(&mut *self)
        .await
        .map_err(failed)?
        .try_into()
    }

    async fn refund_of(
        &mut self,
        refunded_request_id: &str,
    ) -> Result<Option<String>, StoreFailed> {
        sqlx::query_scalar("SELECT request_id FROM wallet_change WHERE refunded_request_id = $1")
            .bind(refunded_request_id)
            .fetch_optional(&mut *self)
            .await
            .map_err(failed)
    }

    async fn apply(
        &mut self,
        membership_id: &str,
        event: &WalletEvent,
    ) -> Result<bool, StoreFailed> {
        let change = event.change();
        let sql = if change < 0 {
            "UPDATE wallet SET balance = balance + $2, recorded_balance = balance + $2 \
             WHERE membership_id = $1 AND balance - reserved + $2 >= 0 \
             RETURNING old.balance AS before, old.recorded_balance AS recorded"
        } else {
            "INSERT INTO wallet (membership_id, balance, aggregate_identifier, recorded_balance) \
             VALUES ($1, $2, '', $2) \
             ON CONFLICT (membership_id) DO UPDATE \
             SET balance = wallet.balance + EXCLUDED.balance, \
                 recorded_balance = wallet.balance + EXCLUDED.balance \
             RETURNING old.balance AS before, old.recorded_balance AS recorded"
        };
        let Some(changed) = sqlx::query_as::<_, ChangedWallet>(sql)
            .bind(member_number(membership_id)?)
            .bind(change)
            .fetch_optional(&mut *self)
            .await
            .map_err(failed)?
        else {
            return Ok(false);
        };
        record_change_of_a_wallet(self, membership_id, &changed, event).await?;
        Ok(true)
    }

    async fn open_wallet(&mut self, membership_id: &str) -> Result<(), StoreFailed> {
        let created: Option<bool> = sqlx::query_scalar(
            "INSERT INTO wallet (membership_id, balance, aggregate_identifier, recorded_balance) \
             VALUES ($1, 0, gen_random_uuid()::text, 0) \
             ON CONFLICT (membership_id) DO UPDATE SET aggregate_identifier = EXCLUDED.aggregate_identifier \
             WHERE wallet.aggregate_identifier = '' \
             RETURNING old.membership_id IS NULL",
        )
        .bind(member_number(membership_id)?)
        .fetch_optional(&mut *self)
        .await
        .map_err(failed)?;
        if created == Some(true) {
            record_wallet_events(self, membership_id, &[WalletEvent::Opened]).await?;
        }
        Ok(())
    }

    async fn record(&mut self, posting: Posting<'_>) -> Result<bool, StoreFailed> {
        let entry = posting.entry();
        let Some(posted_at) = sqlx::query_scalar::<_, OffsetDateTime>(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now()) \
             ON CONFLICT (entry_key) DO NOTHING RETURNING recorded_at",
        )
        .bind(entry.key())
        .fetch_optional(&mut *self)
        .await
        .map_err(failed)?
        else {
            return Ok(false);
        };
        for (account, booked) in entry.changes_of_the_balance_rows() {
            let written = sqlx::query(
                "INSERT INTO account_balance (account_type, account_owner, booked) VALUES ($1, $2, $3) \
                 ON CONFLICT (account_type, account_owner, currency) DO UPDATE \
                 SET booked = account_balance.booked + EXCLUDED.booked, changed_at = now() \
                 WHERE EXCLUDED.booked >= 0 OR account_balance.reserved = 0 \
                    OR account_balance.booked + EXCLUDED.booked >= account_balance.reserved",
            )
            .bind(account.kind.name())
            .bind(&account.owner)
            .bind(booked)
            .execute(&mut *self)
            .await
            .map_err(failed)?
            .rows_affected();
            if written == 0 {
                error!(
                    entry_key = entry.key(),
                    account_type = account.kind.name(),
                    account_owner = account.owner,
                    "The entry {} is not recorded, because it takes what an open hold set aside of the account {} of {}",
                    entry.key(),
                    account.kind.name(),
                    account.owner
                );
                return Err(StoreFailed);
            }
        }
        for line in entry.lines() {
            sqlx::query(
                "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ($1, $2, $3, $4)",
            )
            .bind(entry.key())
            .bind(line.account.kind.name())
            .bind(&line.account.owner)
            .bind(line.amount)
            .execute(&mut *self)
            .await
            .map_err(failed)?;
        }
        crate::adapter::facts::publish(self, entry, posted_at)
            .await
            .map_err(failed)?;
        Ok(true)
    }

    async fn find_entry(&mut self, key: &str) -> Result<Option<Entry>, StoreFailed> {
        let rows = sqlx::query_as::<_, LineRow>(
            "SELECT account_type, account_owner, amount FROM ledger_line WHERE entry_key = $1 ORDER BY line_id",
        )
        .bind(key)
        .fetch_all(&mut *self)
        .await
        .map_err(failed)?;
        if rows.is_empty() {
            return Ok(None);
        }
        let lines = rows
            .into_iter()
            .map(|row| {
                Ok(Line {
                    account: Account {
                        kind: account_type(&row.account_type)?,
                        owner: row.account_owner,
                    },
                    amount: row.amount,
                })
            })
            .collect::<Result<Vec<_>, StoreFailed>>()?;
        Entry::found(key, lines).map(Some).ok_or_else(|| {
            error!(
                entry_key = key,
                "A ledger entry does not balance or names an account wrongly"
            );
            StoreFailed
        })
    }

    async fn open_bank_claim(&mut self, claim: &BankClaim) -> Result<(), StoreFailed> {
        let (refund_request_id, membership_id, payment_id, merchant_id) = match &claim.of {
            ClaimOf::RefundAheadOfBank {
                refund_request_id,
                membership_id,
            } => (Some(refund_request_id), Some(membership_id), None, None),
            ClaimOf::PayoutPaidTwice {
                payment_id,
                merchant_id,
            } => (None, None, Some(payment_id), Some(merchant_id)),
        };
        sqlx::query(
            "INSERT INTO bank_claim \
             (debit_request_id, refund_request_id, membership_id, payment_id, merchant_id, kind, amount, status) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(&claim.debit_request_id)
        .bind(refund_request_id)
        .bind(membership_id)
        .bind(payment_id)
        .bind(merchant_id)
        .bind(claim.of.name())
        .bind(claim.amount)
        .bind(claim.status.name())
        .execute(&mut *self)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn bank_claim_for_update(
        &mut self,
        debit_request_id: &str,
    ) -> Result<Option<BankClaim>, StoreFailed> {
        type Row = (
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            i64,
            String,
        );
        let row = sqlx::query_as::<_, Row>(
            "SELECT debit_request_id, refund_request_id, membership_id, payment_id, merchant_id, amount, status \
             FROM bank_claim WHERE debit_request_id = $1 FOR UPDATE",
        )
        .bind(debit_request_id)
        .fetch_optional(&mut *self)
        .await
        .map_err(failed)?;
        row.map(
            |(
                debit_request_id,
                refund_request_id,
                membership_id,
                payment_id,
                merchant_id,
                amount,
                status,
            )| {
                let of = match (refund_request_id, membership_id, payment_id, merchant_id) {
                    (Some(refund_request_id), Some(membership_id), ..) => {
                        ClaimOf::RefundAheadOfBank {
                            refund_request_id,
                            membership_id,
                        }
                    }
                    (.., Some(payment_id), Some(merchant_id)) => ClaimOf::PayoutPaidTwice {
                        payment_id,
                        merchant_id,
                    },
                    _ => {
                        error!(
                            debit_request_id,
                            "A claim on the bank names neither a refund nor a payout"
                        );
                        return Err(StoreFailed);
                    }
                };
                Ok(BankClaim {
                    debit_request_id,
                    of,
                    amount,
                    status: ClaimStatus::named(&status).ok_or_else(|| {
                        error!(status, "A claim on the bank holds an unknown status");
                        StoreFailed
                    })?,
                })
            },
        )
        .transpose()
    }

    async fn answer_bank_claim(
        &mut self,
        debit_request_id: &str,
        status: ClaimStatus,
    ) -> Result<(), StoreFailed> {
        sqlx::query(
            "UPDATE bank_claim SET status = $2, answered_at = now() WHERE debit_request_id = $1",
        )
        .bind(debit_request_id)
        .bind(status.name())
        .execute(&mut *self)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn recover_bank_claim(&mut self, debit_request_id: &str) -> Result<(), StoreFailed> {
        sqlx::query(
            "UPDATE bank_claim SET status = 'RECOVERED', recovered_at = now() WHERE debit_request_id = $1",
        )
        .bind(debit_request_id)
        .execute(&mut *self)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn approval_carried_out(
        &mut self,
        approval_id: i64,
        outcome: &str,
    ) -> Result<bool, StoreFailed> {
        carried_out_in(self, approval_id, outcome)
            .await
            .map_err(failed)
    }

    async fn refunds_of(&mut self, debit_request_id: &str) -> Result<Vec<Entry>, StoreFailed> {
        refund_entries(self, debit_request_id, false).await
    }

    async fn refunds_before_payout_of(
        &mut self,
        debit_request_id: &str,
    ) -> Result<Vec<Entry>, StoreFailed> {
        refund_entries(self, debit_request_id, true).await
    }

    async fn lock_payout_and_check_reservation(
        &mut self,
        entry_key: &str,
    ) -> Result<bool, StoreFailed> {
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *self)
            .await
            .map_err(failed)?;
        payout_control::lock_obligation(self, entry_key)
            .await
            .map_err(failed)?;
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM payout_obligation o \
             WHERE o.entry_key = $1 AND (
                 EXISTS (SELECT 1 FROM payout_reservation WHERE payment_id = o.payment_id)
                 OR EXISTS (SELECT 1 FROM payout_evidence_hold WHERE payment_id = o.payment_id)))",
        )
        .bind(entry_key)
        .fetch_one(&mut *self)
        .await
        .map_err(failed)
    }

    async fn payout_gate_until_the_commit(
        &mut self,
        merchant_id: &str,
    ) -> Result<PayoutGate, StoreFailed> {
        match payout_control::gate_until_the_commit(self, merchant_id).await {
            Ok(gate) => Ok(gate),
            Err(failure) => Err(failed(failure)),
        }
    }

    async fn obligation_of_payment(
        &mut self,
        payment_id: &str,
    ) -> Result<Option<PayoutObligation>, StoreFailed> {
        let Ok(payment) = payment_id.parse::<i64>() else {
            return Ok(None);
        };
        sqlx::query_as::<_, ObligationRow>(concat!(
            "SELECT ",
            obligation_columns!(),
            " FROM payout_obligation WHERE payment_id = $1"
        ))
        .bind(payment)
        .fetch_optional(&mut *self)
        .await
        .map(|row| row.map(PayoutObligation::from))
        .map_err(failed)
    }

    async fn obligation_of_debit(
        &mut self,
        debit_request_id: &str,
    ) -> Result<Option<PayoutObligation>, StoreFailed> {
        sqlx::query_as::<_, ObligationRow>(concat!(
            "SELECT ",
            obligation_columns!(),
            " FROM payout_obligation WHERE debit_request_id = $1"
        ))
        .bind(debit_request_id)
        .fetch_optional(&mut *self)
        .await
        .map(|row| row.map(PayoutObligation::from))
        .map_err(failed)
    }

    async fn note_obligation(
        &mut self,
        obligation: &PayoutObligation,
        provenance: ObligationProvenance,
        fee: Option<i64>,
    ) -> Result<bool, StoreFailed> {
        let noted = sqlx::query(
            "INSERT INTO payout_obligation \
             (payment_id, debit_request_id, entry_key, merchant_id, owed, offset_kept, sent, fee, provenance, \
              control_incarnation, control_revision) \
             SELECT $1::bigint, $2::varchar, $3::varchar, $4::bigint, $5::bigint, $6::bigint, $7::bigint, \
                    $8::bigint, $9::text, control.incarnation, control.revision \
             FROM (SELECT 1) one LEFT JOIN payout_control control ON $9 = 'LIVE' \
             ON CONFLICT DO NOTHING",
        )
        .bind(number(&obligation.payment_id)?)
        .bind(&obligation.debit_request_id)
        .bind(&obligation.entry_key)
        .bind(member_number(&obligation.merchant_id)?)
        .bind(obligation.owed)
        .bind(obligation.offset)
        .bind(obligation.sent())
        .bind(fee)
        .bind(provenance.name())
        .execute(&mut *self)
        .await
        .map_err(failed)?;
        if noted.rows_affected() == 0 {
            return Ok(false);
        }
        sqlx::query("DELETE FROM payout_obligation_unproven WHERE entry_key = $1")
            .bind(&obligation.entry_key)
            .execute(&mut *self)
            .await
            .map_err(failed)?;
        Ok(true)
    }

    async fn note_obligation_unproven(
        &mut self,
        entry_key: &str,
        reason: ObligationUnproven,
    ) -> Result<(), StoreFailed> {
        sqlx::query(
            "INSERT INTO payout_obligation_unproven (entry_key, reason) VALUES ($1, $2) \
             ON CONFLICT (entry_key) DO UPDATE SET reason = EXCLUDED.reason, seen_at = now()",
        )
        .bind(entry_key)
        .bind(reason.name())
        .execute(&mut *self)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn payable_covers(
        &mut self,
        merchant_id: &str,
        owed: i64,
    ) -> Result<PayableCover, StoreFailed> {
        let row: Option<(i64, i64)> = sqlx::query_as(
            "SELECT booked, reserved FROM account_balance \
             WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1 AND currency = 'KRW' FOR UPDATE",
        )
        .bind(merchant_id)
        .fetch_optional(&mut *self)
        .await
        .map_err(failed)?;
        Ok(match row {
            Some((booked, reserved)) if booked - reserved >= owed => PayableCover::Covered,
            Some((booked, _)) if booked >= owed => PayableCover::Held,
            _ => PayableCover::Short,
        })
    }

    async fn note_refund(
        &mut self,
        refund: &PaymentRefund,
        asked_after_payout: Option<bool>,
    ) -> Result<(), StoreFailed> {
        sqlx::query(
            "INSERT INTO payment_refund \
             (entry_key, payment_id, refund_id, debit_request_id, payer_id, merchant_id, amount, fee, after_payout, \
              asked_after_payout) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(refund.key())
        .bind(number(&refund.payment_id)?)
        .bind(number(&refund.refund_id)?)
        .bind(&refund.debit_request_id)
        .bind(member_number(&refund.payer_id)?)
        .bind(member_number(&refund.merchant_id)?)
        .bind(refund.amount)
        .bind(refund.fee)
        .bind(refund.after_payout)
        .bind(asked_after_payout)
        .execute(&mut *self)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn note_refund_line_unproven(
        &mut self,
        entry_key: &str,
        payment_id: &str,
        reason: ObligationUnproven,
    ) -> Result<(), StoreFailed> {
        sqlx::query(
            "INSERT INTO refund_line_unproven (entry_key, payment_id, reason) VALUES ($1, $2::bigint, $3) \
             ON CONFLICT (entry_key) DO UPDATE SET reason = EXCLUDED.reason, seen_at = now()",
        )
        .bind(entry_key)
        .bind(payment_id)
        .bind(reason.name())
        .execute(&mut *self)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn refund_lines_by_ledger(&mut self, asked: RefundLineBy) -> Result<bool, StoreFailed> {
        let by_ledger: bool = sqlx::query_scalar(match asked {
            RefundLineBy::Caller => {
                "SELECT by_ledger_since IS NOT NULL FROM refund_line_authority FOR SHARE"
            }
            RefundLineBy::Ledger => "SELECT by_ledger_since IS NOT NULL FROM refund_line_authority",
        })
        .fetch_one(&mut *self)
        .await
        .map_err(failed)?;
        if asked == RefundLineBy::Ledger && !by_ledger {
            sqlx::query(
                "UPDATE refund_line_authority SET by_ledger_since = now() WHERE by_ledger_since IS NULL",
            )
            .execute(&mut *self)
            .await
            .map_err(failed)?;
            return Ok(true);
        }
        Ok(by_ledger)
    }

    async fn forget_refund_line_unproven(&mut self, entry_key: &str) -> Result<(), StoreFailed> {
        sqlx::query("DELETE FROM refund_line_unproven WHERE entry_key = $1")
            .bind(entry_key)
            .execute(&mut *self)
            .await
            .map_err(failed)?;
        Ok(())
    }

    async fn line_of_the_refund_recorded(
        &mut self,
        entry_key: &str,
    ) -> Result<Option<bool>, StoreFailed> {
        sqlx::query_scalar("SELECT after_payout FROM payment_refund WHERE entry_key = $1")
            .bind(entry_key)
            .fetch_optional(&mut *self)
            .await
            .map_err(failed)
    }

    async fn claim_balance_rows(&mut self, entry: &Entry) -> Result<Vec<BalanceRow>, StoreFailed> {
        let mut rows = Vec::new();
        for (account, _) in entry.changes_of_the_balance_rows() {
            let row = match locked_balance_row(self, &account).await? {
                Some(row) => row,
                None => {
                    sqlx::query(
                        "INSERT INTO account_balance (account_type, account_owner, booked) VALUES ($1, $2, 0) \
                         ON CONFLICT (account_type, account_owner, currency) DO NOTHING",
                    )
                    .bind(account.kind.name())
                    .bind(&account.owner)
                    .execute(&mut *self)
                    .await
                    .map_err(failed)?;
                    locked_balance_row(self, &account).await?.ok_or_else(|| {
                        error!(
                            account_type = account.kind.name(),
                            account_owner = account.owner,
                            "The balance row of the account {} of {} is neither found nor created",
                            account.kind.name(),
                            account.owner
                        );
                        StoreFailed
                    })?
                }
            };
            rows.push(BalanceRow {
                account,
                booked: row.0,
                reserved: row.1,
            });
        }
        Ok(rows)
    }

    async fn lock_wallet(&mut self, membership_id: &str) -> Result<(), StoreFailed> {
        sqlx::query("SELECT 1 FROM wallet WHERE membership_id = $1 FOR UPDATE")
            .bind(member_number(membership_id)?)
            .fetch_optional(&mut *self)
            .await
            .map_err(failed)?;
        Ok(())
    }

    async fn receivable_of(&mut self, merchant_id: &str) -> Result<i64, StoreFailed> {
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtextextended('merchant-receivables:' || $1, 0))",
        )
        .bind(merchant_id)
        .execute(&mut *self)
        .await
        .map_err(failed)?;
        sqlx::query_scalar(
            "SELECT coalesce(sum(amount), 0)::bigint FROM ledger_line \
             WHERE account_type = 'MERCHANT_RECEIVABLES' AND account_owner = $1",
        )
        .bind(merchant_id)
        .fetch_one(&mut *self)
        .await
        .map_err(failed)
    }
}

async fn refund_entries(
    books: &mut PgConnection,
    debit_request_id: &str,
    before_payout_only: bool,
) -> Result<Vec<Entry>, StoreFailed> {
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT entry_key FROM payment_refund WHERE debit_request_id = $1 \
         AND NOT ($2 AND after_payout) ORDER BY entry_key",
    )
    .bind(debit_request_id)
    .bind(before_payout_only)
    .fetch_all(&mut *books)
    .await
    .map_err(failed)?;
    let mut refunds = Vec::with_capacity(keys.len());
    for key in keys {
        refunds.push(books.find_entry(&key).await?.ok_or_else(|| {
            error!(
                entry_key = key,
                "A refund of a payment names a ledger entry that holds no line"
            );
            StoreFailed
        })?);
    }
    Ok(refunds)
}

macro_rules! obligation_columns {
    () => {
        "payment_id, debit_request_id, entry_key, merchant_id, owed, offset_kept, control_revision"
    };
}
use obligation_columns;

#[derive(sqlx::FromRow)]
struct ObligationRow {
    payment_id: i64,
    debit_request_id: String,
    entry_key: String,
    merchant_id: i64,
    owed: i64,
    offset_kept: i64,
    control_revision: Option<i64>,
}

impl From<ObligationRow> for PayoutObligation {
    fn from(row: ObligationRow) -> Self {
        Self {
            payment_id: row.payment_id.to_string(),
            debit_request_id: row.debit_request_id,
            merchant_id: row.merchant_id.to_string(),
            owed: row.owed,
            offset: row.offset_kept,
            entry_key: row.entry_key,
            control_revision: row.control_revision,
        }
    }
}

fn number(value: &str) -> Result<i64, StoreFailed> {
    value.parse().map_err(|_| {
        error!(value, "A payment or refund id is not a number");
        StoreFailed
    })
}

fn failed(failure: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&failure);
    error!(error = %failure, "The money store failed");
    StoreFailed
}

async fn kept(
    connection: &mut PgConnection,
    action: &ReviewAction,
    observed: Option<RefundObserved>,
) -> Result<(), StoreFailed> {
    sqlx::query(
        "INSERT INTO review_action \
         (request_id, action, outcome, reason, staff, reason_code, reference, subject, observed) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(&action.request_id)
    .bind(action.action.name())
    .bind(action.outcome)
    .bind(&action.reason.note)
    .bind(&action.reason.staff)
    .bind(action.reason.code.name())
    .bind(&action.reason.reference)
    .bind(&action.subject)
    .bind(observed.map(RefundObserved::name))
    .execute(connection)
    .await
    .map_err(failed)?;
    Ok(())
}
