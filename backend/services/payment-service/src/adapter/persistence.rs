use std::time::Duration;

use jaypay_common::{database::Database, metrics::Gauge};
use sqlx::{Row, migrate::Migrator, postgres::PgRow};
use time::OffsetDateTime;
use tracing::error;

use crate::{
    adapter::metrics::{MerchantReconciliationGauges, UnpaidGauges},
    application::{
        ApiKeys, MerchantReconciliations, Merchants, Payments, PayoutStops, Payouts, Sessions,
        StoreFailed, Swept,
    },
    domain::{
        BankAccount, BankAnswer, BankRefusal, ChangedBy, Charge, CheckoutSession, CloseOutcome,
        ENROLLED, ENROLLED_REASON, Equation, FeeRate, IssuedKey, KeyAction, KeyChange, KeyDigest,
        Lift, MembershipId, Merchant, MerchantPayments, MerchantPayout, MerchantPayouts,
        MerchantReconciliation, MerchantStanding, MerchantStatus, Mismatch, NewPayment, NewSession,
        OrderId, Payment, PaymentBooks, PaymentStatus, Payout, PayoutAttempt, PayoutSituation,
        PayoutStatus, PayoutStop, PayoutsToHandle, Period, Price, Reason, ReasonCode,
        ReceivedFilter, ReceivedPayment, ReconcileEvery, ReconcileSchedule, RecordedChange,
        RequestId, ReturnUrl, Sales, ScheduleChange, SessionId, SettlementHold, StopCause,
        StoppedBy, StoredMismatch, Term, TermChange, UnpaidPayment, UnpaidReason, unpaid_by_reason,
    },
};

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

pub const PAYOUTS_STOPPED: &str = "jaypay_settlement_payouts_stopped";
pub const PAYOUTS_STOPPED_HELP: &str = "1 while settlement pays nothing out until a settlement manager lifts the payout stop, 0 while it pays out";

macro_rules! columns {
    () => {
        "payment_id, request_id, request_membership_id, franchise_id, request_price, fee_rate_basis_points, \
         fee, payout, payment_status, requested_at, approved_at, sweep_attempts"
    };
}

macro_rules! select_where {
    ($condition:literal) => {
        concat!("SELECT ", columns!(), " FROM payment WHERE ", $condition)
    };
}

macro_rules! merchant_mismatched {
    ($merchant:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM merchant_reconciliation_mismatch held \
             WHERE held.merchant_id = ",
            $merchant,
            " AND held.resolved_at IS NULL)"
        )
    };
}

macro_rules! merchant_stopped {
    ($merchant:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM payout_stop stopped \
             WHERE stopped.merchant_id = ",
            $merchant,
            " AND stopped.lifted_at IS NULL)"
        )
    };
}

macro_rules! merchant_held {
    ($merchant:literal) => {
        concat!(
            "(",
            merchant_mismatched!($merchant),
            " OR ",
            merchant_stopped!($merchant),
            ")"
        )
    };
}

macro_rules! stop_columns {
    () => {
        "reason, stopped_at, lifted_by, lift_reason, lifted_at, cause, merchant_id::text AS merchant_id, \
         stopped_by, reason_code, reference"
    };
}

macro_rules! select_payouts_where {
    ($condition:literal) => {
        concat!(
            "SELECT payout.payout_id, payout.merchant_id, payout.amount, payout.bank_name, \
             payout.bank_account_number, payout.payout_status, payout.requested_at, payout.answered_at, \
             payout.refusal_code, payout.refusal_message, payout.acknowledged_at, \
             payout_payment.payment_id, payout_payment.attempt, payment.payment_status, \
             NOT EXISTS (SELECT 1 FROM payout_payment later \
                         WHERE later.payment_id = payout_payment.payment_id \
                           AND later.attempt > payout_payment.attempt) AS last_attempt, \
             (SELECT review_action.outcome FROM review_action \
              WHERE review_action.payout_id = payout.payout_id AND review_action.outcome IS NOT NULL \
              ORDER BY review_action.action_id DESC LIMIT 1) AS outcome \
             FROM payout \
             JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
             JOIN payment ON payment.payment_id = payout_payment.payment_id WHERE ",
            $condition
        )
    };
}

macro_rules! last_attempt_of_payment {
    () => {
        "SELECT payout_payment.attempt, payout.bank_name, payout.bank_account_number, payout.payout_status \
         FROM payout_payment JOIN payout ON payout.payout_id = payout_payment.payout_id \
         WHERE payout_payment.payment_id = $1 \
         ORDER BY payout_payment.attempt DESC LIMIT 1"
    };
}

macro_rules! answered_status {
    ($change:literal) => {
        concat!(
            "WITH changed AS (UPDATE payout SET ",
            $change,
            " WHERE request_id = $1 AND payout_status = ANY($2) RETURNING payout_status) \
             SELECT payout_status FROM changed UNION ALL \
             SELECT payout_status FROM payout WHERE request_id = $1 AND NOT EXISTS (SELECT 1 FROM changed)"
        )
    };
}

macro_rules! the_last_attempt_of_a_paid_payment_of_a_merchant_switched_on {
    () => {
        "NOT EXISTS (SELECT 1 FROM payout_payment later \
                     WHERE later.payment_id = payout_payment.payment_id \
                       AND later.attempt > payout_payment.attempt) \
         AND EXISTS (SELECT 1 FROM payment \
                     WHERE payment.payment_id = payout_payment.payment_id \
                       AND payment.payment_status = 'PAID' \
                       AND NOT EXISTS (SELECT 1 FROM merchant \
                                       WHERE merchant.merchant_id = payment.franchise_id \
                                         AND merchant.merchant_status <> 'ACTIVE'))"
    };
}

macro_rules! change_columns {
    () => {
        "change_id, term, value_before, value_after, reason_code, reason, reference, staff, changed_at"
    };
}

macro_rules! key_columns {
    () => {
        "key_id, merchant_id, key_prefix, created_at, revoked_at"
    };
}

macro_rules! select_session_where {
    ($condition:literal) => {
        concat!(
            "SELECT session_id, merchant_id, order_id, order_name, amount, return_url, created_at, \
             expires_at, expires_at <= now() AS lapsed FROM checkout_session WHERE ",
            $condition
        )
    };
}

pub struct PgStore {
    database: Database,
    payouts_stopped: Gauge,
    unpaid: UnpaidGauges,
    reconciliation: MerchantReconciliationGauges,
}

impl PgStore {
    pub fn new(
        database: Database,
        payouts_stopped: Gauge,
        unpaid: UnpaidGauges,
        reconciliation: MerchantReconciliationGauges,
    ) -> Self {
        Self {
            database,
            payouts_stopped,
            unpaid,
            reconciliation,
        }
    }

    async fn rows(&self, query: SqlQuery<'_>) -> Result<Vec<PgRow>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        query.fetch_all(&mut *connection).await.map_err(failed)
    }

    async fn row(&self, query: SqlQuery<'_>) -> Result<Option<PgRow>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        query.fetch_optional(&mut *connection).await.map_err(failed)
    }

    async fn changed(&self, query: SqlQuery<'_>) -> Result<bool, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let done = query.execute(&mut *connection).await.map_err(failed)?;
        Ok(done.rows_affected() > 0)
    }

    async fn payment(&self, query: SqlQuery<'_>) -> Result<Option<Payment>, StoreFailed> {
        self.row(query).await?.as_ref().map(payment).transpose()
    }

    async fn payments(&self, query: SqlQuery<'_>) -> Result<Vec<Payment>, StoreFailed> {
        self.rows(query).await?.iter().map(payment).collect()
    }

    fn report(&self, stop: &Option<PayoutStop>) {
        self.payouts_stopped
            .set(i64::from(stop.as_ref().is_some_and(PayoutStop::active)));
    }
}

type SqlQuery<'q> = sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>;

fn failed(failure: sqlx::Error) -> StoreFailed {
    error!(error = %failure, "The payment store failed");
    StoreFailed
}

fn unreadable(column: &str) -> StoreFailed {
    error!(
        column,
        "A stored payment holds a value this version does not read"
    );
    StoreFailed
}

fn member(row: &PgRow, column: &str) -> Result<MembershipId, StoreFailed> {
    let number: i64 = row.try_get(column).map_err(failed)?;
    MembershipId::parse(&number.to_string()).ok_or_else(|| unreadable(column))
}

fn fee_rate(row: &PgRow) -> Result<FeeRate, StoreFailed> {
    let basis_points: i32 = row.try_get("fee_rate_basis_points").map_err(failed)?;
    FeeRate::new(i64::from(basis_points)).ok_or_else(|| unreadable("fee_rate_basis_points"))
}

fn payment(row: &PgRow) -> Result<Payment, StoreFailed> {
    let text = |column: &str| row.try_get::<String, _>(column).map_err(failed);
    let whole = |column: &str| row.try_get::<i64, _>(column).map_err(failed);
    Ok(Payment {
        id: whole("payment_id")?,
        request: NewPayment {
            request_id: RequestId::parse(&text("request_id")?)
                .ok_or_else(|| unreadable("request_id"))?,
            payer: member(row, "request_membership_id")?,
            merchant: member(row, "franchise_id")?,
            price: Price::new(whole("request_price")?)
                .ok_or_else(|| unreadable("request_price"))?,
        },
        fee_rate: fee_rate(row)?,
        charge: Charge {
            fee: whole("fee")?,
            payout: whole("payout")?,
        },
        status: PaymentStatus::parse(&text("payment_status")?)
            .ok_or_else(|| unreadable("payment_status"))?,
        requested_at: row.try_get("requested_at").map_err(failed)?,
        approved_at: row.try_get("approved_at").map_err(failed)?,
    })
}

fn payout_status(row: &PgRow, column: &str) -> Result<Option<PayoutStatus>, StoreFailed> {
    row.try_get::<Option<String>, _>(column)
        .map_err(failed)?
        .map(|status| PayoutStatus::parse(&status).ok_or_else(|| unreadable(column)))
        .transpose()
}

fn unpaid_payment(row: &PgRow) -> Result<UnpaidPayment, StoreFailed> {
    let (reason, last_payout) = waiting(row)?;
    Ok(UnpaidPayment {
        payment: payment(row)?,
        reason,
        last_payout,
    })
}

type LastPayout = Option<(i64, PayoutStatus)>;

fn waiting(row: &PgRow) -> Result<(UnpaidReason, LastPayout), StoreFailed> {
    let switched_on = row
        .try_get::<Option<String>, _>("merchant_status")
        .map_err(failed)?
        .is_none_or(|status| status == MerchantStatus::Active.as_str());
    let hold = row
        .try_get::<Option<String>, _>("settlement_hold")
        .map_err(failed)?
        .and_then(|hold| SettlementHold::parse(&hold));
    let held: bool = row.try_get("merchant_held").map_err(failed)?;
    let stopped: bool = row.try_get("merchant_stopped").map_err(failed)?;
    let merchant = if stopped {
        MerchantPayouts::Stopped
    } else if held {
        MerchantPayouts::NotReconciled
    } else {
        MerchantPayouts::Flow
    };
    let last_payout_id: Option<i64> = row.try_get("last_payout_id").map_err(failed)?;
    let last_payout = last_payout_id.zip(payout_status(row, "last_payout_status")?);
    Ok((
        UnpaidReason::of_merchant(
            switched_on,
            merchant,
            last_payout.map(|(_, status)| status),
            hold,
        ),
        last_payout,
    ))
}

fn received_payment(row: &PgRow) -> Result<ReceivedPayment, StoreFailed> {
    let payment = payment(row)?;
    let order_id = row
        .try_get::<Option<String>, _>("order_id")
        .map_err(failed)?
        .map(|order_id| OrderId::parse(&order_id).ok_or_else(|| unreadable("order_id")))
        .transpose()?;
    let unpaid = if payment.status == PaymentStatus::Paid {
        Some(waiting(row)?.0)
    } else {
        None
    };
    Ok(ReceivedPayment {
        payment,
        order_id,
        unpaid,
    })
}

fn merchant_payout(row: &PgRow) -> Result<MerchantPayout, StoreFailed> {
    let payment_ids: Vec<i64> = row.try_get("payment_ids").map_err(failed)?;
    let attempts: Vec<i32> = row.try_get("attempts").map_err(failed)?;
    Ok(MerchantPayout {
        id: row.try_get("payout_id").map_err(failed)?,
        request_id: row.try_get("request_id").map_err(failed)?,
        amount: row.try_get("amount").map_err(failed)?,
        account: BankAccount {
            bank_name: row.try_get("bank_name").map_err(failed)?,
            account_number: row.try_get("bank_account_number").map_err(failed)?,
        },
        status: payout_status(row, "payout_status")?.ok_or_else(|| unreadable("payout_status"))?,
        refusal_code: row.try_get("refusal_code").map_err(failed)?,
        requested_at: row.try_get("requested_at").map_err(failed)?,
        answered_at: row.try_get("answered_at").map_err(failed)?,
        payments: payment_ids.into_iter().zip(attempts).collect(),
    })
}

fn payout(row: &PgRow) -> Result<Payout, StoreFailed> {
    let payment_status: String = row.try_get("payment_status").map_err(failed)?;
    Ok(Payout {
        id: row.try_get("payout_id").map_err(failed)?,
        attempt: PayoutAttempt {
            payment_id: row.try_get("payment_id").map_err(failed)?,
            attempt: row.try_get("attempt").map_err(failed)?,
            account: BankAccount {
                bank_name: row.try_get("bank_name").map_err(failed)?,
                account_number: row.try_get("bank_account_number").map_err(failed)?,
            },
        },
        merchant: member(row, "merchant_id")?,
        amount: row.try_get("amount").map_err(failed)?,
        status: payout_status(row, "payout_status")?.ok_or_else(|| unreadable("payout_status"))?,
        refusal: row
            .try_get::<Option<String>, _>("refusal_code")
            .map_err(failed)?
            .map(|code| -> Result<BankRefusal, StoreFailed> {
                Ok(BankRefusal {
                    code,
                    message: row
                        .try_get::<Option<String>, _>("refusal_message")
                        .map_err(failed)?
                        .unwrap_or_default(),
                })
            })
            .transpose()?,
        requested_at: row.try_get("requested_at").map_err(failed)?,
        answered_at: row.try_get("answered_at").map_err(failed)?,
        acknowledged_at: row.try_get("acknowledged_at").map_err(failed)?,
        payment_status: PaymentStatus::parse(&payment_status)
            .ok_or_else(|| unreadable("payment_status"))?,
        last_attempt: row.try_get("last_attempt").map_err(failed)?,
        outcome: row
            .try_get::<Option<String>, _>("outcome")
            .map_err(failed)?
            .as_deref()
            .and_then(CloseOutcome::parse),
    })
}

fn statuses(statuses: &[PayoutStatus]) -> Vec<&'static str> {
    statuses.iter().map(|status| status.as_str()).collect()
}

fn attempt_of(payment_id: i64, row: &PgRow) -> Result<(PayoutAttempt, PayoutStatus), StoreFailed> {
    Ok((
        PayoutAttempt {
            payment_id,
            attempt: row.try_get("attempt").map_err(failed)?,
            account: BankAccount {
                bank_name: row.try_get("bank_name").map_err(failed)?,
                account_number: row.try_get("bank_account_number").map_err(failed)?,
            },
        },
        payout_status(row, "payout_status")?.ok_or_else(|| unreadable("payout_status"))?,
    ))
}

async fn insert_action(
    transaction: &mut sqlx::PgConnection,
    payment_id: i64,
    payout_id: Option<i64>,
    action: &str,
    status_before: &str,
    reason: &Reason,
    outcome: Option<CloseOutcome>,
) -> Result<(), StoreFailed> {
    sqlx::query(
        "INSERT INTO review_action \
         (payment_id, payout_id, action, status_before, reason_code, reason, reference, staff, outcome) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(payment_id)
    .bind(payout_id)
    .bind(action)
    .bind(status_before)
    .bind(reason.code.as_str())
    .bind(&reason.note)
    .bind(&reason.reference)
    .bind(&reason.staff)
    .bind(outcome.map(CloseOutcome::as_str))
    .execute(transaction)
    .await
    .map_err(failed)?;
    Ok(())
}

fn merchant(row: &PgRow) -> Result<Merchant, StoreFailed> {
    Ok(Merchant {
        id: member(row, "merchant_id")?,
        fee_rate: fee_rate(row)?,
        status: MerchantStatus::parse(
            &row.try_get::<String, _>("merchant_status")
                .map_err(failed)?,
        )
        .ok_or_else(|| unreadable("merchant_status"))?,
    })
}

fn recorded_change(row: &PgRow) -> Result<RecordedChange, StoreFailed> {
    let term: String = row.try_get("term").map_err(failed)?;
    Ok(RecordedChange {
        id: row.try_get("change_id").map_err(failed)?,
        change: TermChange {
            term: Term::parse(&term).ok_or_else(|| unreadable("term"))?,
            before: row.try_get("value_before").map_err(failed)?,
            after: row.try_get("value_after").map_err(failed)?,
        },
        reason_code: row.try_get("reason_code").map_err(failed)?,
        reason: row.try_get("reason").map_err(failed)?,
        reference: row.try_get("reference").map_err(failed)?,
        staff: row.try_get("staff").map_err(failed)?,
        changed_at: row.try_get("changed_at").map_err(failed)?,
    })
}

struct Columns {
    terms: Vec<&'static str>,
    before: Vec<Option<String>>,
    after: Vec<String>,
}

fn columns_of(changes: Vec<TermChange>) -> Columns {
    let mut columns = Columns {
        terms: Vec::new(),
        before: Vec::new(),
        after: Vec::new(),
    };
    for change in changes {
        columns.terms.push(change.term.as_str());
        columns.before.push(change.before);
        columns.after.push(change.after);
    }
    columns
}

fn payout_stop(row: &PgRow) -> Result<PayoutStop, StoreFailed> {
    let lifted_at = row.try_get("lifted_at").map_err(failed)?;
    let lift = match lifted_at {
        Some(lifted_at) => Some(Lift {
            lifted_by: row.try_get("lifted_by").map_err(failed)?,
            reason: row.try_get("lift_reason").map_err(failed)?,
            lifted_at,
        }),
        None => None,
    };
    let cause: String = row.try_get("cause").map_err(failed)?;
    let stopped_by = match StopCause::parse(&cause).ok_or_else(|| unreadable("cause"))? {
        StopCause::LedgerDoesNotReconcile => None,
        StopCause::Staff => {
            let code: String = row.try_get("reason_code").map_err(failed)?;
            Some(StoppedBy {
                staff: row.try_get("stopped_by").map_err(failed)?,
                code: ReasonCode::parse(&code).ok_or_else(|| unreadable("reason_code"))?,
                reference: row.try_get("reference").map_err(failed)?,
            })
        }
    };
    let merchant = row
        .try_get::<Option<String>, _>("merchant_id")
        .map_err(failed)?
        .map(|merchant| MembershipId::parse(&merchant).ok_or_else(|| unreadable("merchant_id")))
        .transpose()?;
    Ok(PayoutStop {
        reason: row.try_get("reason").map_err(failed)?,
        stopped_at: row.try_get("stopped_at").map_err(failed)?,
        lift,
        merchant,
        stopped_by,
    })
}

fn issued_key(row: &PgRow) -> Result<IssuedKey, StoreFailed> {
    Ok(IssuedKey {
        id: row.try_get("key_id").map_err(failed)?,
        merchant: member(row, "merchant_id")?,
        prefix: row.try_get("key_prefix").map_err(failed)?,
        created_at: row.try_get("created_at").map_err(failed)?,
        revoked_at: row.try_get("revoked_at").map_err(failed)?,
    })
}

fn checkout_session(row: &PgRow) -> Result<CheckoutSession, StoreFailed> {
    let text = |column: &str| row.try_get::<String, _>(column).map_err(failed);
    Ok(CheckoutSession {
        id: SessionId::parse(&text("session_id")?).ok_or_else(|| unreadable("session_id"))?,
        order: NewSession {
            merchant: member(row, "merchant_id")?,
            order_id: OrderId::parse(&text("order_id")?).ok_or_else(|| unreadable("order_id"))?,
            order_name: text("order_name")?,
            price: Price::new(row.try_get("amount").map_err(failed)?)
                .ok_or_else(|| unreadable("amount"))?,
            return_url: ReturnUrl::parse(&text("return_url")?)
                .ok_or_else(|| unreadable("return_url"))?,
        },
        created_at: row.try_get("created_at").map_err(failed)?,
        expires_at: row.try_get("expires_at").map_err(failed)?,
        lapsed: row.try_get("lapsed").map_err(failed)?,
    })
}

async fn record_key_change(
    connection: &mut sqlx::PgConnection,
    key: &IssuedKey,
    action: KeyAction,
    by: &ChangedBy,
) -> Result<(), StoreFailed> {
    let reason = by.reason();
    sqlx::query(
        "INSERT INTO merchant_api_key_change \
         (merchant_id, key_id, action, changed_by, staff, reason_code, reason, reference) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(key.merchant.number())
    .bind(key.id)
    .bind(action.as_str())
    .bind(by.kind())
    .bind(reason.map(|reason| reason.staff.as_str()))
    .bind(reason.map(|reason| reason.code.as_str()))
    .bind(reason.map(|reason| reason.note.as_str()))
    .bind(reason.and_then(|reason| reason.reference.as_deref()))
    .execute(connection)
    .await
    .map_err(failed)?;
    Ok(())
}

fn key_change(row: &PgRow) -> Result<KeyChange, StoreFailed> {
    let action: String = row.try_get("action").map_err(failed)?;
    Ok(KeyChange {
        id: row.try_get("change_id").map_err(failed)?,
        key_id: row.try_get("key_id").map_err(failed)?,
        prefix: row.try_get("key_prefix").map_err(failed)?,
        action: KeyAction::parse(&action).ok_or_else(|| unreadable("action"))?,
        changed_by: row.try_get("changed_by").map_err(failed)?,
        staff: row.try_get("staff").map_err(failed)?,
        reason_code: row.try_get("reason_code").map_err(failed)?,
        reason: row.try_get("reason").map_err(failed)?,
        reference: row.try_get("reference").map_err(failed)?,
        service: row.try_get("service").map_err(failed)?,
        changed_at: row.try_get("changed_at").map_err(failed)?,
    })
}

impl ApiKeys for PgStore {
    async fn issue(
        &self,
        merchant: &MembershipId,
        prefix: &str,
        digest: &KeyDigest,
        by: &ChangedBy,
    ) -> Result<IssuedKey, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let row = sqlx::query(concat!(
            "INSERT INTO merchant_api_key (merchant_id, key_prefix, key_hash, created_at) \
             VALUES ($1, $2, $3, now()) RETURNING ",
            key_columns!()
        ))
        .bind(merchant.number())
        .bind(prefix)
        .bind(digest.as_bytes())
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let issued = issued_key(&row)?;
        record_key_change(&mut transaction, &issued, KeyAction::Issued, by).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(issued)
    }

    async fn key_changes_of(
        &self,
        merchant: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<KeyChange>, StoreFailed> {
        self.rows(
            sqlx::query(
                "SELECT change.change_id, change.key_id, key.key_prefix, change.action, change.changed_by, \
                 change.staff, change.reason_code, change.reason, change.reference, change.service, change.changed_at \
                 FROM merchant_api_key_change change \
                 JOIN merchant_api_key key ON key.key_id = change.key_id \
                 WHERE change.merchant_id = $1 AND ($2::bigint IS NULL OR change.change_id < $2) \
                 ORDER BY change.change_id DESC LIMIT $3",
            )
            .bind(merchant.number())
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(key_change)
        .collect()
    }

    async fn keys_of(&self, merchant: &MembershipId) -> Result<Vec<IssuedKey>, StoreFailed> {
        self.rows(
            sqlx::query(concat!(
                "SELECT ",
                key_columns!(),
                " FROM merchant_api_key WHERE merchant_id = $1 ORDER BY key_id"
            ))
            .bind(merchant.number()),
        )
        .await?
        .iter()
        .map(issued_key)
        .collect()
    }

    async fn revoke(
        &self,
        merchant: &MembershipId,
        key_id: i64,
        by: &ChangedBy,
    ) -> Result<Option<IssuedKey>, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let Some(row) = sqlx::query(concat!(
            "SELECT ",
            key_columns!(),
            " FROM merchant_api_key WHERE key_id = $1 AND merchant_id = $2 FOR UPDATE"
        ))
        .bind(key_id)
        .bind(merchant.number())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let found = issued_key(&row)?;
        if found.revoked_at.is_some() {
            return Ok(Some(found));
        }
        let row = sqlx::query(concat!(
            "UPDATE merchant_api_key SET revoked_at = now() WHERE key_id = $1 RETURNING ",
            key_columns!()
        ))
        .bind(key_id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let revoked = issued_key(&row)?;
        record_key_change(&mut transaction, &revoked, KeyAction::Revoked, by).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(revoked))
    }

    async fn holder(&self, digest: &KeyDigest) -> Result<Option<MembershipId>, StoreFailed> {
        self.row(
            sqlx::query(
                "SELECT merchant_id FROM merchant_api_key \
                 WHERE key_hash = $1 AND revoked_at IS NULL",
            )
            .bind(digest.as_bytes()),
        )
        .await?
        .as_ref()
        .map(|row| member(row, "merchant_id"))
        .transpose()
    }
}

impl Sessions for PgStore {
    async fn open(
        &self,
        id: &SessionId,
        order: &NewSession,
        lifetime: Duration,
    ) -> Result<CheckoutSession, StoreFailed> {
        self.changed(
            sqlx::query(
                "INSERT INTO checkout_session (session_id, merchant_id, order_id, order_name, amount, \
                 return_url, created_at, expires_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, now(), now() + make_interval(secs => $7)) \
                 ON CONFLICT (merchant_id, order_id) DO NOTHING",
            )
            .bind(id.as_str())
            .bind(order.merchant.number())
            .bind(order.order_id.as_str())
            .bind(&order.order_name)
            .bind(order.price.amount())
            .bind(order.return_url.as_str())
            .bind(lifetime.as_secs_f64()),
        )
        .await?;
        self.row(
            sqlx::query(select_session_where!("merchant_id = $1 AND order_id = $2"))
                .bind(order.merchant.number())
                .bind(order.order_id.as_str()),
        )
        .await?
        .as_ref()
        .map(checkout_session)
        .transpose()?
        .ok_or_else(|| unreadable("session_id"))
    }

    async fn session(&self, id: &SessionId) -> Result<Option<CheckoutSession>, StoreFailed> {
        self.row(sqlx::query(select_session_where!("session_id = $1")).bind(id.as_str()))
            .await?
            .as_ref()
            .map(checkout_session)
            .transpose()
    }
}

impl Payments for PgStore {
    async fn find_by_request_id(
        &self,
        request_id: &RequestId,
    ) -> Result<Option<Payment>, StoreFailed> {
        self.payment(sqlx::query(select_where!("request_id = $1")).bind(request_id.as_str()))
            .await
    }

    async fn claim(
        &self,
        request: &NewPayment,
        fee_rate: FeeRate,
        charge: Charge,
    ) -> Result<Payment, StoreFailed> {
        self.changed(
            sqlx::query(
                "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
                 fee_rate_basis_points, fee, payout, payment_status, requested_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, 'REQUESTED', now()) \
                 ON CONFLICT (request_id) DO NOTHING",
            )
            .bind(request.request_id.as_str())
            .bind(request.payer.number())
            .bind(request.merchant.number())
            .bind(request.price.amount())
            .bind(fee_rate.basis_points())
            .bind(charge.fee)
            .bind(charge.payout),
        )
        .await?;
        self.find_by_request_id(&request.request_id)
            .await?
            .ok_or_else(|| unreadable("request_id"))
    }

    async fn conclude(&self, id: i64, outcome: PaymentStatus) -> Result<bool, StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payment SET payment_status = $2, \
                 approved_at = CASE WHEN $2 = 'PAID' THEN now() END \
                 WHERE payment_id = $1 AND payment_status = 'REQUESTED'",
            )
            .bind(id)
            .bind(outcome.as_str()),
        )
        .await
    }

    async fn find(&self, id: i64) -> Result<Option<Payment>, StoreFailed> {
        self.payment(sqlx::query(select_where!("payment_id = $1")).bind(id))
            .await
    }

    async fn paid_by(
        &self,
        membership_id: &MembershipId,
        limit: i64,
    ) -> Result<Vec<Payment>, StoreFailed> {
        self.payments(
            sqlx::query(select_where!(
                "request_membership_id = $1 ORDER BY requested_at DESC, payment_id DESC LIMIT $2"
            ))
            .bind(membership_id.number())
            .bind(limit),
        )
        .await
    }

    async fn given_up(&self, attempts: i32) -> Result<i64, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_scalar(
            "SELECT count(*) FROM payment \
             WHERE payment_status = 'REQUESTED' AND sweep_attempts >= $1",
        )
        .bind(attempts)
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)
    }

    async fn reviews(&self, attempts: i32) -> Result<Vec<Swept>, StoreFailed> {
        let rows = self
            .rows(
                sqlx::query(concat!(
                    select_where!("payment_status = 'REQUESTED' AND sweep_attempts >= $1"),
                    " ORDER BY requested_at, payment_id"
                ))
                .bind(attempts),
            )
            .await?;
        rows.iter()
            .map(|row| {
                Ok(Swept {
                    payment: payment(row)?,
                    attempt: row.try_get("sweep_attempts").map_err(failed)?,
                })
            })
            .collect()
    }

    async fn note_retry(
        &self,
        id: i64,
        attempts: i32,
        reason: &Reason,
    ) -> Result<Option<Payment>, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let Some(row) = sqlx::query(concat!(
            select_where!(
                "payment_id = $1 AND payment_status = 'REQUESTED' AND sweep_attempts >= $2"
            ),
            " FOR UPDATE"
        ))
        .bind(id)
        .bind(attempts)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        sqlx::query(
            "INSERT INTO review_action \
             (payment_id, action, status_before, reason_code, reason, reference, staff) \
             VALUES ($1, 'RETRY', 'REQUESTED', $2, $3, $4, $5)",
        )
        .bind(id)
        .bind(reason.code.as_str())
        .bind(&reason.note)
        .bind(&reason.reference)
        .bind(&reason.staff)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        payment(&row).map(Some)
    }

    async fn sweep_next(
        &self,
        retry_after: Duration,
        attempts: i32,
        swept: &[i64],
    ) -> Result<Option<Swept>, StoreFailed> {
        let row = self
            .row(
                sqlx::query(concat!(
                    "UPDATE payment SET sweep_attempts = sweep_attempts + 1 \
                     WHERE payment_id = (SELECT payment_id FROM payment \
                                         WHERE payment_status = 'REQUESTED' AND sweep_attempts < $1 \
                                           AND requested_at < now() - make_interval(secs => $2 * (sweep_attempts + 1)) \
                                           AND payment_id <> ALL($3) \
                                         LIMIT 1 FOR UPDATE SKIP LOCKED) \
                     RETURNING ",
                    columns!()
                ))
                .bind(attempts)
                .bind(retry_after.as_secs_f64())
                .bind(swept),
            )
            .await?;
        row.map(|row| {
            Ok(Swept {
                payment: payment(&row)?,
                attempt: row.try_get("sweep_attempts").map_err(failed)?,
            })
        })
        .transpose()
    }

    async fn payable(&self) -> Result<Vec<Payment>, StoreFailed> {
        self.payments(sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM payment WHERE payment_status = 'PAID' AND NOT EXISTS (SELECT 1 FROM merchant \
             WHERE merchant.merchant_id = payment.franchise_id AND merchant.merchant_status <> 'ACTIVE') \
             AND NOT ",
            merchant_held!("payment.franchise_id"),
            " ORDER BY payment_id"
        )))
        .await
    }

    async fn settle(&self, id: i64) -> Result<bool, StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payment SET payment_status = 'SETTLED', settled_at = now() \
                 WHERE payment_id = $1 AND payment_status = 'PAID'",
            )
            .bind(id),
        )
        .await
    }

    async fn received(
        &self,
        filter: &ReceivedFilter,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ReceivedPayment>, StoreFailed> {
        self.rows(
            sqlx::query(concat!(
                "SELECT listed.*, payout.payout_status AS last_payout_status FROM (SELECT ",
                columns!(),
                ", settlement_hold, \
                 (SELECT merchant.merchant_status FROM merchant \
                  WHERE merchant.merchant_id = payment.franchise_id) AS merchant_status, ",
                merchant_mismatched!("payment.franchise_id"),
                " AS merchant_held, ",
                merchant_stopped!("payment.franchise_id"),
                " AS merchant_stopped, \
                 (SELECT checkout_session.order_id FROM checkout_session \
                  WHERE checkout_session.session_id = payment.request_id \
                    AND checkout_session.merchant_id = payment.franchise_id \
                    AND checkout_session.amount = payment.request_price) AS order_id, \
                 (SELECT payout_payment.payout_id FROM payout_payment \
                  WHERE payout_payment.payment_id = payment.payment_id \
                  ORDER BY payout_payment.attempt DESC LIMIT 1) AS last_payout_id \
                 FROM payment WHERE franchise_id = $1 \
                   AND ($2::timestamptz IS NULL OR requested_at >= $2) \
                   AND ($3::timestamptz IS NULL OR requested_at < $3) \
                   AND ($4::text IS NULL OR payment_status = $4) \
                   AND ($5::text IS NULL OR EXISTS (SELECT 1 FROM checkout_session \
                        WHERE checkout_session.merchant_id = payment.franchise_id \
                          AND checkout_session.order_id = $5 \
                          AND checkout_session.session_id = payment.request_id \
                          AND checkout_session.amount = payment.request_price)) \
                   AND ($6::bigint IS NULL OR payment_id < $6) \
                 ORDER BY payment_id DESC LIMIT $7) listed \
                 LEFT JOIN payout ON payout.payout_id = listed.last_payout_id \
                 ORDER BY listed.payment_id DESC"
            ))
            .bind(filter.merchant.number())
            .bind(filter.period.from)
            .bind(filter.period.to)
            .bind(filter.status.map(PaymentStatus::as_str))
            .bind(filter.order_id.as_ref().map(OrderId::as_str))
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(received_payment)
        .collect()
    }

    async fn sales(&self, merchant: &MembershipId, period: Period) -> Result<Sales, StoreFailed> {
        let row = self
            .row(
                sqlx::query(
                    "SELECT count(*) AS count, \
                     coalesce(sum(request_price), 0)::bigint AS sales, \
                     coalesce(sum(fee), 0)::bigint AS fees, \
                     coalesce(sum(payout) FILTER (WHERE payment_status = 'SETTLED'), 0)::bigint AS paid_out, \
                     coalesce(sum(payout) FILTER (WHERE payment_status = 'PAID'), 0)::bigint AS not_paid_out \
                     FROM payment WHERE franchise_id = $1 AND payment_status IN ('PAID', 'SETTLED') \
                       AND ($2::timestamptz IS NULL OR requested_at >= $2) \
                       AND ($3::timestamptz IS NULL OR requested_at < $3)",
                )
                .bind(merchant.number())
                .bind(period.from)
                .bind(period.to),
            )
            .await?
            .ok_or_else(|| unreadable("count"))?;
        let whole = |column: &str| row.try_get::<i64, _>(column).map_err(failed);
        Ok(Sales {
            count: whole("count")?,
            sales: whole("sales")?,
            fees: whole("fees")?,
            paid_out: whole("paid_out")?,
            not_paid_out: whole("not_paid_out")?,
        })
    }
}

impl Merchants for PgStore {
    async fn enroll(&self, id: &MembershipId, fee_rate: FeeRate) -> Result<Merchant, StoreFailed> {
        let enrolled = Merchant {
            id: id.clone(),
            fee_rate,
            status: MerchantStatus::Active,
        };
        let columns = columns_of(enrolled.changes_from(None));
        self.changed(
            sqlx::query(
                "WITH enrolled AS ( \
                     INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
                     VALUES ($1, $2, $3) ON CONFLICT (merchant_id) DO NOTHING \
                     RETURNING merchant_id) \
                 INSERT INTO merchant_term_change \
                     (merchant_id, term, value_before, value_after, reason_code, reason) \
                 SELECT enrolled.merchant_id, change.term, NULL, change.value_after, $6, $7 \
                 FROM enrolled, unnest($4::text[], $5::text[]) WITH ORDINALITY \
                     AS change(term, value_after, position) \
                 ORDER BY change.position",
            )
            .bind(id.number())
            .bind(fee_rate.basis_points())
            .bind(MerchantStatus::Active.as_str())
            .bind(&columns.terms)
            .bind(&columns.after)
            .bind(ENROLLED)
            .bind(ENROLLED_REASON),
        )
        .await?;
        self.merchant(id)
            .await?
            .ok_or_else(|| unreadable("merchant_id"))
    }

    async fn merchant(&self, id: &MembershipId) -> Result<Option<Merchant>, StoreFailed> {
        self.row(
            sqlx::query(
                "SELECT merchant_id, fee_rate_basis_points, merchant_status FROM merchant \
                 WHERE merchant_id = $1",
            )
            .bind(id.number()),
        )
        .await?
        .as_ref()
        .map(merchant)
        .transpose()
    }

    async fn save_merchant(
        &self,
        saved: &Merchant,
        reason: &Reason,
    ) -> Result<Merchant, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let created = sqlx::query(
            "INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
             VALUES ($1, $2, $3) ON CONFLICT (merchant_id) DO NOTHING RETURNING merchant_id",
        )
        .bind(saved.id.number())
        .bind(saved.fee_rate.basis_points())
        .bind(saved.status.as_str())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        let before = match created {
            Some(_) => None,
            None => {
                let row = sqlx::query(
                    "SELECT merchant_id, fee_rate_basis_points, merchant_status FROM merchant \
                     WHERE merchant_id = $1 FOR UPDATE",
                )
                .bind(saved.id.number())
                .fetch_one(&mut *transaction)
                .await
                .map_err(failed)?;
                Some(merchant(&row)?)
            }
        };
        let changes = saved.changes_from(before.as_ref());
        if changes.is_empty() {
            return Ok(saved.clone());
        }
        if before.is_some() {
            sqlx::query(
                "UPDATE merchant SET fee_rate_basis_points = $2, merchant_status = $3 \
                 WHERE merchant_id = $1",
            )
            .bind(saved.id.number())
            .bind(saved.fee_rate.basis_points())
            .bind(saved.status.as_str())
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        }
        let columns = columns_of(changes);
        sqlx::query(
            "INSERT INTO merchant_term_change \
                 (merchant_id, term, value_before, value_after, reason_code, reason, reference, staff) \
             SELECT $1, change.term, change.value_before, change.value_after, $5, $6, $7, $8 \
             FROM unnest($2::text[], $3::text[], $4::text[]) WITH ORDINALITY \
                 AS change(term, value_before, value_after, position) \
             ORDER BY change.position",
        )
        .bind(saved.id.number())
        .bind(&columns.terms)
        .bind(&columns.before)
        .bind(&columns.after)
        .bind(reason.code.as_str())
        .bind(&reason.note)
        .bind(&reason.reference)
        .bind(&reason.staff)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(saved.clone())
    }

    async fn standing(&self, id: &MembershipId) -> Result<Option<MerchantStanding>, StoreFailed> {
        let Some(row) = self
            .row(
                sqlx::query(concat!(
                    "SELECT merchant.merchant_id, merchant.fee_rate_basis_points, merchant.merchant_status, \
                     suspension.* FROM merchant \
                     LEFT JOIN LATERAL (SELECT ",
                    change_columns!(),
                    " FROM merchant_term_change \
                       WHERE merchant_term_change.merchant_id = merchant.merchant_id \
                         AND term = 'STATUS' AND value_after = 'SUSPENDED' \
                       ORDER BY change_id DESC LIMIT 1) suspension \
                     ON merchant.merchant_status = 'SUSPENDED' \
                     WHERE merchant.merchant_id = $1"
                ))
                .bind(id.number()),
            )
            .await?
        else {
            return Ok(None);
        };
        let suspended: Option<i64> = row.try_get("change_id").map_err(failed)?;
        Ok(Some(MerchantStanding {
            merchant: merchant(&row)?,
            suspension: suspended.map(|_| recorded_change(&row)).transpose()?,
        }))
    }

    async fn changes_of(
        &self,
        id: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<RecordedChange>, StoreFailed> {
        self.rows(
            sqlx::query(concat!(
                "SELECT ",
                change_columns!(),
                " FROM merchant_term_change WHERE merchant_id = $1 \
                   AND ($2::bigint IS NULL OR change_id < $2) \
                 ORDER BY change_id DESC LIMIT $3"
            ))
            .bind(id.number())
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(recorded_change)
        .collect()
    }
}

impl Payouts for PgStore {
    async fn attempt(
        &self,
        attempt: &PayoutAttempt,
        merchant: &MembershipId,
        amount: i64,
    ) -> Result<(PayoutAttempt, PayoutStatus), StoreFailed> {
        self.changed(
            sqlx::query(
                "WITH previous AS ( \
                     SELECT payout_payment.attempt, payout.payout_status \
                     FROM payout_payment JOIN payout ON payout.payout_id = payout_payment.payout_id \
                     WHERE payout_payment.payment_id = $6 \
                     ORDER BY payout_payment.attempt DESC LIMIT 1), \
                 claimed AS ( \
                     INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, requested_at) \
                     SELECT $1, $2, $3, $4, $5, 'UNCONFIRMED', now() \
                     WHERE coalesce((SELECT attempt FROM previous), 0) = $7 - 1 \
                       AND coalesce((SELECT payout_status = ANY($8) FROM previous), true) \
                       AND NOT EXISTS (SELECT 1 FROM payout_payment earlier \
                                       JOIN payout closed ON closed.payout_id = earlier.payout_id \
                                       WHERE earlier.payment_id = $6 AND closed.payout_status = 'CLOSED_BUT_PAID') \
                     ON CONFLICT (request_id) DO NOTHING \
                     RETURNING payout_id) \
                 INSERT INTO payout_payment (payout_id, payment_id, attempt) \
                 SELECT payout_id, $6, $7 FROM claimed",
            )
            .bind(attempt.request_id())
            .bind(merchant.number())
            .bind(amount)
            .bind(&attempt.account.bank_name)
            .bind(&attempt.account.account_number)
            .bind(attempt.payment_id)
            .bind(attempt.attempt)
            .bind(statuses(&PayoutStatus::BEFORE_A_NEW_ATTEMPT)),
        )
        .await?;
        self.last_attempt(attempt.payment_id)
            .await?
            .ok_or_else(|| unreadable("payout_payment"))
    }

    async fn last_attempt(
        &self,
        payment_id: i64,
    ) -> Result<Option<(PayoutAttempt, PayoutStatus)>, StoreFailed> {
        self.row(sqlx::query(last_attempt_of_payment!()).bind(payment_id))
            .await?
            .as_ref()
            .map(|row| attempt_of(payment_id, row))
            .transpose()
    }

    async fn answered(
        &self,
        attempt: &PayoutAttempt,
        answer: &BankAnswer,
        review_after: Duration,
    ) -> Result<PayoutStatus, StoreFailed> {
        let open = statuses(&PayoutStatus::OPEN);
        let query = match (answer.status(), answer) {
            (Some(status), _) => sqlx::query(answered_status!(
                "payout_status = $3, refusal_code = $4, refusal_message = $5, unanswered_since = NULL, \
                 answered_at = CASE WHEN $3 = 'PROCESSING' THEN answered_at ELSE now() END"
            ))
            .bind(attempt.request_id())
            .bind(open)
            .bind(status.as_str())
            .bind(answer.refusal().map(|refusal| refusal.code.clone()))
            .bind(answer.refusal().map(|refusal| refusal.message.clone())),
            (None, BankAnswer::NotAnswered) => sqlx::query(answered_status!(
                "unanswered_since = coalesce(unanswered_since, now()), \
                 payout_status = CASE WHEN coalesce(unanswered_since, now()) <= now() - make_interval(secs => $3) \
                                      THEN 'NEEDS_REVIEW' ELSE payout_status END"
            ))
            .bind(attempt.request_id())
            .bind(open)
            .bind(review_after.as_secs_f64()),
            (None, _) => sqlx::query("SELECT payout_status FROM payout WHERE request_id = $1")
                .bind(attempt.request_id()),
        };
        let row = self.row(query).await?.ok_or_else(|| unreadable("payout"))?;
        payout_status(&row, "payout_status")?.ok_or_else(|| unreadable("payout_status"))
    }

    async fn hold(&self, payment_id: i64, hold: SettlementHold) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payment SET settlement_hold = $2, settlement_held_at = now() \
                 WHERE payment_id = $1 AND payment_status = 'PAID' \
                   AND settlement_hold IS DISTINCT FROM $2",
            )
            .bind(payment_id)
            .bind(hold.as_str()),
        )
        .await?;
        Ok(())
    }

    async fn release(&self, payment_id: i64, held: &[SettlementHold]) -> Result<(), StoreFailed> {
        let held: Vec<&str> = held.iter().map(|hold| hold.as_str()).collect();
        self.changed(
            sqlx::query(
                "UPDATE payment SET settlement_hold = NULL, settlement_held_at = NULL \
                 WHERE payment_id = $1 AND settlement_hold = ANY($2)",
            )
            .bind(payment_id)
            .bind(held),
        )
        .await?;
        Ok(())
    }

    async fn unpaid(&self) -> Result<Vec<UnpaidPayment>, StoreFailed> {
        let unpaid = self
            .rows(sqlx::query(concat!(
                "SELECT paid.*, payout.payout_status AS last_payout_status FROM (SELECT ",
                columns!(),
                ", settlement_hold, \
                 (SELECT merchant.merchant_status FROM merchant \
                  WHERE merchant.merchant_id = payment.franchise_id) AS merchant_status, ",
                merchant_mismatched!("payment.franchise_id"),
                " AS merchant_held, ",
                merchant_stopped!("payment.franchise_id"),
                " AS merchant_stopped, \
                 (SELECT payout_payment.payout_id FROM payout_payment \
                  WHERE payout_payment.payment_id = payment.payment_id \
                  ORDER BY payout_payment.attempt DESC LIMIT 1) AS last_payout_id \
                 FROM payment WHERE payment_status = 'PAID') paid \
                 LEFT JOIN payout ON payout.payout_id = paid.last_payout_id \
                 ORDER BY paid.payment_id"
            )))
            .await?
            .iter()
            .map(unpaid_payment)
            .collect::<Result<Vec<_>, _>>()?;
        self.unpaid
            .report(unpaid_by_reason(&unpaid, OffsetDateTime::now_utc()));
        Ok(unpaid)
    }

    async fn to_handle(
        &self,
        processing_alert: Duration,
    ) -> Result<Vec<PayoutsToHandle>, StoreFailed> {
        let row = self
            .row(
                sqlx::query(
                    "SELECT \
                     count(*) FILTER (WHERE payout_status = 'CLOSED_BUT_PAID' \
                                        AND acknowledged_at IS NULL) AS closed_but_paid, \
                     count(*) FILTER (WHERE payout_status = 'PROCESSING' \
                                        AND requested_at <= now() - make_interval(secs => $1)) AS processing_overdue, \
                     count(*) FILTER (WHERE payout_status = 'NEEDS_REVIEW') AS needs_review, \
                     count(*) FILTER (WHERE payout_status = 'PAID_DESPITE_REFUSAL' \
                                        AND acknowledged_at IS NULL) AS paid_despite_refusal \
                     FROM payout WHERE payout_status IN ('CLOSED_BUT_PAID', 'PROCESSING', 'NEEDS_REVIEW', 'PAID_DESPITE_REFUSAL')",
                )
                .bind(processing_alert.as_secs_f64()),
            )
            .await?
            .ok_or_else(|| unreadable("payout"))?;
        let to_handle = PayoutSituation::ALL
            .into_iter()
            .map(|situation| {
                Ok(PayoutsToHandle {
                    situation,
                    payouts: row
                        .try_get(situation.as_str().to_lowercase().as_str())
                        .map_err(failed)?,
                })
            })
            .collect::<Result<Vec<_>, StoreFailed>>()?;
        self.unpaid.report_to_handle(to_handle.clone());
        Ok(to_handle)
    }

    async fn payouts(&self, status: PayoutStatus, limit: i64) -> Result<Vec<Payout>, StoreFailed> {
        self.rows(
            sqlx::query(select_payouts_where!(
                "payout.payout_status = $1 ORDER BY payout.payout_id DESC LIMIT $2"
            ))
            .bind(status.as_str())
            .bind(limit),
        )
        .await?
        .iter()
        .map(payout)
        .collect()
    }

    async fn payout(&self, id: i64) -> Result<Option<Payout>, StoreFailed> {
        self.row(sqlx::query(select_payouts_where!("payout.payout_id = $1")).bind(id))
            .await?
            .as_ref()
            .map(payout)
            .transpose()
    }

    async fn payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<MerchantPayout>, StoreFailed> {
        self.rows(
            sqlx::query(
                "SELECT payout_id, request_id, amount, bank_name, bank_account_number, payout_status, \
                 refusal_code, requested_at, answered_at, \
                 ARRAY(SELECT payout_payment.payment_id FROM payout_payment \
                       WHERE payout_payment.payout_id = payout.payout_id \
                       ORDER BY payout_payment.payment_id, payout_payment.attempt) AS payment_ids, \
                 ARRAY(SELECT payout_payment.attempt FROM payout_payment \
                       WHERE payout_payment.payout_id = payout.payout_id \
                       ORDER BY payout_payment.payment_id, payout_payment.attempt) AS attempts \
                 FROM payout WHERE merchant_id = $1 \
                   AND ($2::timestamptz IS NULL OR requested_at >= $2) \
                   AND ($3::timestamptz IS NULL OR requested_at < $3) \
                   AND ($4::bigint IS NULL OR payout_id < $4) \
                 ORDER BY payout_id DESC LIMIT $5",
            )
            .bind(merchant.number())
            .bind(period.from)
            .bind(period.to)
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(merchant_payout)
        .collect()
    }

    async fn note_ask(
        &self,
        payout_id: i64,
        reason: &Reason,
    ) -> Result<Option<(PayoutAttempt, Payment)>, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let Some(waiting) = sqlx::query(concat!(
            "SELECT payout_payment.payment_id, payout_payment.attempt, payout.bank_name, \
             payout.bank_account_number, payout.payout_status \
             FROM payout JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
             WHERE payout.payout_id = $1 AND payout.payout_status = ANY($2) AND ",
            the_last_attempt_of_a_paid_payment_of_a_merchant_switched_on!(),
            " FOR UPDATE OF payout"
        ))
        .bind(payout_id)
        .bind(statuses(&PayoutStatus::OPEN))
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let payment_id: i64 = waiting.try_get("payment_id").map_err(failed)?;
        let (attempt, status) = attempt_of(payment_id, &waiting)?;
        let Some(paid) = sqlx::query(select_where!("payment_id = $1"))
            .bind(payment_id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(failed)?
        else {
            return Ok(None);
        };
        insert_action(
            &mut transaction,
            payment_id,
            Some(payout_id),
            "ASK_BANK_AGAIN",
            status.as_str(),
            reason,
            None,
        )
        .await?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some((attempt, payment(&paid)?)))
    }

    async fn note_new_attempt(
        &self,
        payout_id: i64,
        reason: &Reason,
    ) -> Result<Option<(i64, PayoutAttempt, Payment)>, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let Some(refused) = sqlx::query(concat!(
            "SELECT payout_payment.payment_id, payout_payment.attempt, payout.bank_name, \
             payout.bank_account_number, payout.payout_status, payout.merchant_id, payout.amount \
             FROM payout JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
             WHERE payout.payout_id = $1 AND payout.payout_status = 'REFUSED' \
               AND NOT EXISTS (SELECT 1 FROM payout_payment earlier \
                               JOIN payout closed ON closed.payout_id = earlier.payout_id \
                               WHERE earlier.payment_id = payout_payment.payment_id \
                                 AND closed.payout_status = 'CLOSED_BUT_PAID') AND ",
            the_last_attempt_of_a_paid_payment_of_a_merchant_switched_on!(),
            " AND NOT ",
            merchant_held!("payout.merchant_id"),
            " FOR UPDATE OF payout"
        ))
        .bind(payout_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let payment_id: i64 = refused.try_get("payment_id").map_err(failed)?;
        let (previous, _) = attempt_of(payment_id, &refused)?;
        let next = PayoutAttempt {
            attempt: previous.attempt + 1,
            ..previous
        };
        let Some(new_payout) = sqlx::query_scalar::<_, i64>(
            "INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, requested_at) \
             VALUES ($1, $2, $3, $4, $5, 'UNCONFIRMED', now()) \
             ON CONFLICT (request_id) DO NOTHING RETURNING payout_id",
        )
        .bind(next.request_id())
        .bind(refused.try_get::<i64, _>("merchant_id").map_err(failed)?)
        .bind(refused.try_get::<i64, _>("amount").map_err(failed)?)
        .bind(&next.account.bank_name)
        .bind(&next.account.account_number)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        sqlx::query(
            "INSERT INTO payout_payment (payout_id, payment_id, attempt) VALUES ($1, $2, $3)",
        )
        .bind(new_payout)
        .bind(payment_id)
        .bind(next.attempt)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        insert_action(
            &mut transaction,
            payment_id,
            Some(payout_id),
            "NEW_ATTEMPT",
            PayoutStatus::Refused.as_str(),
            reason,
            None,
        )
        .await?;
        let paid = sqlx::query(select_where!("payment_id = $1"))
            .bind(payment_id)
            .fetch_one(&mut *transaction)
            .await
            .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some((new_payout, next, payment(&paid)?)))
    }

    async fn acknowledge(
        &self,
        payout_id: i64,
        acknowledged: PayoutStatus,
        reason: &Reason,
    ) -> Result<bool, StoreFailed> {
        let action = match acknowledged {
            PayoutStatus::ClosedButPaid => "ACKNOWLEDGE_CLOSED_BUT_PAID",
            _ => "ACKNOWLEDGE",
        };
        self.changed(
            sqlx::query(
                "WITH acknowledged AS ( \
                     UPDATE payout SET acknowledged_at = now() \
                     WHERE payout_id = $1 AND payout_status = $6 AND acknowledged_at IS NULL \
                     RETURNING payout_id) \
                 INSERT INTO review_action \
                 (payment_id, payout_id, action, status_before, reason_code, reason, reference, staff) \
                 SELECT payout_payment.payment_id, $1, $7, $6, $2, $3, $4, $5 \
                 FROM acknowledged JOIN payout_payment ON payout_payment.payout_id = acknowledged.payout_id",
            )
            .bind(payout_id)
            .bind(reason.code.as_str())
            .bind(&reason.note)
            .bind(&reason.reference)
            .bind(&reason.staff)
            .bind(acknowledged.as_str())
            .bind(action),
        )
        .await
    }

    async fn close(
        &self,
        payout_id: i64,
        closed_as: PayoutStatus,
        outcome: Option<CloseOutcome>,
        reason: &Reason,
    ) -> Result<Option<Payment>, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let Some(payment_id) = sqlx::query_scalar::<_, i64>(
            "UPDATE payout SET payout_status = $2, answered_at = now(), unanswered_since = NULL, \
                    closed_without_the_bank = $3 \
             FROM payout_payment \
             WHERE payout.payout_id = $1 AND payout.payout_status = 'NEEDS_REVIEW' \
               AND payout_payment.payout_id = payout.payout_id \
               AND NOT EXISTS (SELECT 1 FROM payout_payment later \
                               WHERE later.payment_id = payout_payment.payment_id \
                                 AND later.attempt > payout_payment.attempt) \
             RETURNING payout_payment.payment_id",
        )
        .bind(payout_id)
        .bind(closed_as.as_str())
        .bind(outcome == Some(CloseOutcome::ClosedWithoutTheBank))
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let action = match closed_as {
            PayoutStatus::ClosedAsPaid => "CLOSE_AS_PAID",
            _ => "CLOSE_AS_NOT_PAID",
        };
        insert_action(
            &mut transaction,
            payment_id,
            Some(payout_id),
            action,
            PayoutStatus::NeedsReview.as_str(),
            reason,
            outcome,
        )
        .await?;
        let paid = sqlx::query(select_where!("payment_id = $1"))
            .bind(payment_id)
            .fetch_one(&mut *transaction)
            .await
            .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(payment(&paid)?))
    }

    async fn closed_without_the_bank(&self) -> Result<Vec<PayoutAttempt>, StoreFailed> {
        self.rows(sqlx::query(
            "SELECT payout_payment.payment_id, payout_payment.attempt, payout.bank_name, \
             payout.bank_account_number, payout.payout_status \
             FROM payout JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
             WHERE payout.payout_status = 'CLOSED_AS_NOT_PAID' AND payout.closed_without_the_bank \
               AND payout.bank_answered_after_close_at IS NULL \
             ORDER BY payout.payout_id",
        ))
        .await?
        .iter()
        .map(|row| {
            let payment_id = row.try_get("payment_id").map_err(failed)?;
            attempt_of(payment_id, row).map(|(attempt, _)| attempt)
        })
        .collect()
    }

    async fn answered_after_close(
        &self,
        attempt: &PayoutAttempt,
        answer: &BankAnswer,
    ) -> Result<bool, StoreFailed> {
        let status = match answer.status() {
            Some(status) if status.moved_money() => PayoutStatus::ClosedButPaid,
            Some(PayoutStatus::Refused | PayoutStatus::NotSent) => PayoutStatus::ClosedAsNotPaid,
            _ => return Ok(false),
        };
        self.changed(
            sqlx::query(
                "UPDATE payout SET payout_status = $2, bank_answered_after_close_at = now(), \
                        refusal_code = coalesce($3, refusal_code), refusal_message = coalesce($4, refusal_message) \
                 WHERE request_id = $1 AND payout_status = 'CLOSED_AS_NOT_PAID' \
                   AND closed_without_the_bank AND bank_answered_after_close_at IS NULL",
            )
            .bind(attempt.request_id())
            .bind(status.as_str())
            .bind(answer.refusal().map(|refusal| refusal.code.clone()))
            .bind(answer.refusal().map(|refusal| refusal.message.clone())),
        )
        .await
        .map(|changed| changed && status == PayoutStatus::ClosedButPaid)
    }

    async fn paid_after_close(&self, payment_id: i64) -> Result<bool, StoreFailed> {
        Ok(self
            .row(
                sqlx::query(
                    "SELECT 1 FROM payout_payment JOIN payout ON payout.payout_id = payout_payment.payout_id \
                     WHERE payout_payment.payment_id = $1 AND payout.payout_status = 'CLOSED_BUT_PAID'",
                )
                .bind(payment_id),
            )
            .await?
            .is_some())
    }

    async fn note_settle_again(
        &self,
        payment_id: i64,
        reason: &Reason,
    ) -> Result<Option<Payment>, StoreFailed> {
        let ledger_holds: Vec<&str> = SettlementHold::ALL
            .into_iter()
            .filter(|hold| hold.from_the_ledger())
            .map(SettlementHold::as_str)
            .collect();
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let Some(held) = sqlx::query_scalar::<_, String>(concat!(
            "SELECT settlement_hold FROM payment \
             WHERE payment_id = $1 AND payment_status = 'PAID' AND settlement_hold = ANY($2) \
               AND NOT EXISTS (SELECT 1 FROM merchant \
                               WHERE merchant.merchant_id = payment.franchise_id \
                                 AND merchant.merchant_status <> 'ACTIVE') \
               AND NOT ",
            merchant_held!("payment.franchise_id"),
            " FOR UPDATE"
        ))
        .bind(payment_id)
        .bind(ledger_holds)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        insert_action(
            &mut transaction,
            payment_id,
            None,
            "SETTLE_AGAIN",
            &held,
            reason,
            None,
        )
        .await?;
        let released = sqlx::query(concat!(
            "UPDATE payment SET settlement_hold = NULL, settlement_held_at = NULL \
             WHERE payment_id = $1 RETURNING ",
            columns!()
        ))
        .bind(payment_id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(payment(&released)?))
    }
}

fn stored_mismatch(row: &PgRow) -> Result<StoredMismatch, StoredMismatchUnread> {
    let equation: String = row.try_get("equation")?;
    Ok(StoredMismatch {
        id: row.try_get("mismatch_id")?,
        mismatch: Mismatch {
            merchant: row.try_get("merchant_id")?,
            equation: Equation::parse(&equation).ok_or(StoredMismatchUnread::Equation)?,
            expected: row.try_get("expected")?,
            in_flight: row.try_get("in_flight")?,
            found: row.try_get("found")?,
        },
        first_seen_at: row.try_get("first_seen_at")?,
        last_checked_at: row.try_get("last_checked_at")?,
        resolved_at: row.try_get("resolved_at")?,
    })
}

enum StoredMismatchUnread {
    Column(sqlx::Error),
    Equation,
}

impl From<sqlx::Error> for StoredMismatchUnread {
    fn from(failure: sqlx::Error) -> Self {
        Self::Column(failure)
    }
}

impl From<StoredMismatchUnread> for StoreFailed {
    fn from(unread: StoredMismatchUnread) -> Self {
        match unread {
            StoredMismatchUnread::Column(failure) => failed(failure),
            StoredMismatchUnread::Equation => unreadable("equation"),
        }
    }
}

const MERCHANT_RECONCILIATION_LOCK: i64 = 283;

impl MerchantReconciliations for PgStore {
    async fn payment_books(&self) -> Result<PaymentBooks, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let up_to: i64 = sqlx::query_scalar("SELECT coalesce(max(payment_id), 0) FROM payment")
            .fetch_one(&mut *transaction)
            .await
            .map_err(failed)?;
        let rows = sqlx::query(
            "SELECT franchise_id, \
                    coalesce(sum(request_price) FILTER (WHERE payment_status IN ('PAID', 'SETTLED')), 0)::bigint AS sales, \
                    coalesce(sum(fee) FILTER (WHERE payment_status IN ('PAID', 'SETTLED')), 0)::bigint AS fees, \
                    coalesce(sum(payout) FILTER (WHERE payment_status = 'SETTLED'), 0)::bigint AS paid_out, \
                    coalesce(sum(payout) FILTER (WHERE payment_status = 'PAID'), 0)::bigint AS not_paid_out, \
                    coalesce(sum(payout) FILTER (WHERE payment_status = 'PAID' AND tried), 0)::bigint AS tried_payouts, \
                    coalesce(sum(payout) FILTER (WHERE payment_status = 'REQUESTED'), 0)::bigint AS requested_payouts, \
                    coalesce(sum(fee) FILTER (WHERE payment_status = 'REQUESTED'), 0)::bigint AS requested_fees, \
                    count(*) FILTER (WHERE (payment_status = 'SETTLED' AND paid_payouts \
                                              - CASE WHEN paid_payouts > 1 THEN acknowledged_closed_but_paid ELSE 0 END <> 1) \
                                        OR (payment_status NOT IN ('PAID', 'SETTLED') AND paid_payouts > 0)) AS out_of_step \
             FROM (SELECT payment.franchise_id, payment.payment_status, payment.request_price, payment.fee, payment.payout, \
                          EXISTS (SELECT 1 FROM payout_payment \
                                  WHERE payout_payment.payment_id = payment.payment_id) AS tried, \
                          (SELECT count(*) FROM payout_payment \
                           JOIN payout ON payout.payout_id = payout_payment.payout_id \
                           WHERE payout_payment.payment_id = payment.payment_id \
                             AND payout.payout_status = ANY($1)) AS paid_payouts, \
                          (SELECT count(*) FROM payout_payment \
                           JOIN payout ON payout.payout_id = payout_payment.payout_id \
                           WHERE payout_payment.payment_id = payment.payment_id \
                             AND payout.payout_status = 'CLOSED_BUT_PAID' \
                             AND payout.acknowledged_at IS NOT NULL) AS acknowledged_closed_but_paid \
                   FROM payment) counted \
             GROUP BY franchise_id",
        )
        .bind(
            PayoutStatus::ALL
                .into_iter()
                .filter(|status| status.moved_money())
                .map(PayoutStatus::as_str)
                .collect::<Vec<_>>(),
        )
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        let mut books = PaymentBooks {
            up_to,
            ..PaymentBooks::default()
        };
        for row in rows {
            let whole = |column: &str| row.try_get::<i64, _>(column).map_err(failed);
            books.fees += whole("fees")?;
            books.requested_fees += whole("requested_fees")?;
            books.merchants.insert(
                whole("franchise_id")?,
                MerchantPayments {
                    sales: whole("sales")?,
                    fees: whole("fees")?,
                    paid_out: whole("paid_out")?,
                    not_paid_out: whole("not_paid_out")?,
                    tried_payouts: whole("tried_payouts")?,
                    requested_payouts: whole("requested_payouts")?,
                    payouts_out_of_step: whole("out_of_step")?,
                },
            );
        }
        Ok(books)
    }

    async fn note_reconciliation(&self, up_to: i64, found: &[Mismatch]) -> Result<(), StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(MERCHANT_RECONCILIATION_LOCK)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        for mismatch in found {
            sqlx::query(
                "INSERT INTO merchant_reconciliation_mismatch \
                 (merchant_id, equation, expected, in_flight, found, first_seen_at, last_checked_at) \
                 VALUES ($1, $2, $3, $4, $5, now(), now()) \
                 ON CONFLICT (merchant_id, equation) WHERE resolved_at IS NULL DO UPDATE \
                 SET expected = EXCLUDED.expected, in_flight = EXCLUDED.in_flight, \
                     found = EXCLUDED.found, last_checked_at = EXCLUDED.last_checked_at",
            )
            .bind(mismatch.merchant)
            .bind(mismatch.equation.as_str())
            .bind(mismatch.expected)
            .bind(mismatch.in_flight)
            .bind(mismatch.found)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        }
        sqlx::query(
            "UPDATE merchant_reconciliation_mismatch open SET resolved_at = now() \
             WHERE resolved_at IS NULL AND NOT EXISTS ( \
                 SELECT 1 FROM unnest($1::bigint[], $2::text[]) AS seen(merchant_id, equation) \
                 WHERE seen.merchant_id IS NOT DISTINCT FROM open.merchant_id \
                   AND seen.equation = open.equation)",
        )
        .bind(
            found
                .iter()
                .map(|mismatch| mismatch.merchant)
                .collect::<Vec<_>>(),
        )
        .bind(
            found
                .iter()
                .map(|mismatch| mismatch.equation.as_str())
                .collect::<Vec<_>>(),
        )
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO merchant_reconciliation_run (run, checked_at, up_to) VALUES (true, now(), $1) \
             ON CONFLICT (run) DO UPDATE SET checked_at = EXCLUDED.checked_at, up_to = EXCLUDED.up_to",
        )
        .bind(up_to)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)
    }

    async fn merchant_reconciliation(
        &self,
        merchant: Option<&MembershipId>,
    ) -> Result<MerchantReconciliation, StoreFailed> {
        let checked_at = self
            .row(sqlx::query(
                "SELECT checked_at FROM merchant_reconciliation_run",
            ))
            .await?
            .map(|row| row.try_get("checked_at").map_err(failed))
            .transpose()?;
        let mismatches = self
            .rows(
                sqlx::query(
                    "SELECT mismatch_id, merchant_id, equation, expected, in_flight, found, \
                     first_seen_at, last_checked_at, resolved_at FROM merchant_reconciliation_mismatch \
                     WHERE resolved_at IS NULL AND ($1::bigint IS NULL OR merchant_id = $1) \
                     ORDER BY mismatch_id",
                )
                .bind(merchant.map(MembershipId::number)),
            )
            .await?
            .iter()
            .map(|row| stored_mismatch(row).map_err(StoreFailed::from))
            .collect::<Result<Vec<_>, _>>()?;
        let reconciliation = MerchantReconciliation {
            checked_at,
            mismatches,
        };
        if merchant.is_none() {
            self.reconciliation
                .report(reconciliation.gauges(OffsetDateTime::now_utc()));
        }
        Ok(reconciliation)
    }

    async fn note_reconcile_again(
        &self,
        merchant: &MembershipId,
        state_before: &str,
        reason: &Reason,
    ) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "INSERT INTO review_action \
                 (merchant_id, action, status_before, reason_code, reason, reference, staff) \
                 VALUES ($1, 'RECONCILE_AGAIN', $2, $3, $4, $5, $6)",
            )
            .bind(merchant.number())
            .bind(state_before)
            .bind(reason.code.as_str())
            .bind(&reason.note)
            .bind(&reason.reference)
            .bind(&reason.staff),
        )
        .await
        .map(|_| ())
    }

    async fn schedule(&self, starting: ReconcileEvery) -> Result<ReconcileSchedule, StoreFailed> {
        let row = self
            .row(
                sqlx::query(
                    "SELECT every.seconds AS every_seconds, schedule.changed_at, run.checked_at, \
                     run.checked_at IS NULL \
                       OR run.checked_at + make_interval(secs => every.seconds) <= now() AS due \
                     FROM (SELECT 1) AS one \
                     LEFT JOIN merchant_reconciliation_schedule schedule ON true \
                     LEFT JOIN merchant_reconciliation_run run ON true \
                     CROSS JOIN LATERAL (SELECT coalesce(schedule.every_seconds, $1::integer) AS seconds) AS every",
                )
                .bind(stored_seconds(starting)),
            )
            .await?
            .ok_or(StoreFailed)?;
        let seconds: i32 = row.try_get("every_seconds").map_err(failed)?;
        let every = ReconcileEvery::of_seconds(i64::from(seconds)).ok_or_else(|| {
            error!(
                every_seconds = seconds,
                "The stored schedule of the reconciliation of each merchant is out of range"
            );
            StoreFailed
        })?;
        self.reconciliation.report_every(every.seconds());
        Ok(ReconcileSchedule {
            every,
            changed_at: row.try_get("changed_at").map_err(failed)?,
            checked_at: row.try_get("checked_at").map_err(failed)?,
            due: row.try_get("due").map_err(failed)?,
        })
    }

    async fn change_schedule(
        &self,
        starting: ReconcileEvery,
        every: ReconcileEvery,
        reason: &Reason,
    ) -> Result<Option<ReconcileSchedule>, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        sqlx::query(
            "INSERT INTO merchant_reconciliation_schedule (schedule, every_seconds, changed_at) \
             VALUES (true, $1, now()) ON CONFLICT (schedule) DO NOTHING",
        )
        .bind(stored_seconds(starting))
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let before: i32 = sqlx::query_scalar(
            "SELECT every_seconds FROM merchant_reconciliation_schedule FOR UPDATE",
        )
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        if i64::from(before) == every.seconds() {
            return Ok(None);
        }
        sqlx::query(
            "UPDATE merchant_reconciliation_schedule SET every_seconds = $1, changed_at = now()",
        )
        .bind(stored_seconds(every))
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO merchant_reconciliation_schedule_change \
             (every_seconds_before, every_seconds_after, reason_code, reason, reference, staff) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(before)
        .bind(stored_seconds(every))
        .bind(reason.code.as_str())
        .bind(&reason.note)
        .bind(&reason.reference)
        .bind(&reason.staff)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        self.schedule(starting).await.map(Some)
    }

    async fn schedule_changes(&self, limit: i64) -> Result<Vec<ScheduleChange>, StoreFailed> {
        self.rows(
            sqlx::query(
                "SELECT every_seconds_before, every_seconds_after, reason_code, reason, reference, \
                 staff, changed_at FROM merchant_reconciliation_schedule_change \
                 ORDER BY change_id DESC LIMIT $1",
            )
            .bind(limit),
        )
        .await?
        .iter()
        .map(|row| {
            Ok(ScheduleChange {
                every_before: i64::from(row.try_get::<i32, _>("every_seconds_before")?),
                every_after: i64::from(row.try_get::<i32, _>("every_seconds_after")?),
                reason_code: row.try_get("reason_code")?,
                reason: row.try_get("reason")?,
                reference: row.try_get("reference")?,
                staff: row.try_get("staff")?,
                changed_at: row.try_get("changed_at")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map_err(failed)
    }
}

fn stored_seconds(every: ReconcileEvery) -> i32 {
    i32::try_from(every.seconds()).expect("a schedule of at most a day fits an integer")
}

impl PayoutStops for PgStore {
    async fn latest(&self) -> Result<Option<PayoutStop>, StoreFailed> {
        let latest = self
            .row(sqlx::query(concat!(
                "SELECT ",
                stop_columns!(),
                " FROM payout_stop WHERE merchant_id IS NULL ORDER BY stop_id DESC LIMIT 1"
            )))
            .await?
            .as_ref()
            .map(payout_stop)
            .transpose()?;
        self.report(&latest);
        Ok(latest)
    }

    async fn merchant_stops(&self) -> Result<Vec<PayoutStop>, StoreFailed> {
        self.rows(sqlx::query(concat!(
            "SELECT ",
            stop_columns!(),
            " FROM payout_stop WHERE merchant_id IS NOT NULL AND lifted_at IS NULL ORDER BY merchant_id"
        )))
        .await?
        .iter()
        .map(payout_stop)
        .collect()
    }

    async fn stop(&self, reason: &str) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "INSERT INTO payout_stop (reason, stopped_at) VALUES ($1, now()) ON CONFLICT DO NOTHING",
            )
            .bind(reason),
        )
        .await?;
        self.payouts_stopped.set(1);
        Ok(())
    }

    async fn stop_by_staff(
        &self,
        merchant: Option<&MembershipId>,
        reason: &Reason,
    ) -> Result<Option<PayoutStop>, StoreFailed> {
        let stopped = self
            .row(
                sqlx::query(concat!(
                    "INSERT INTO payout_stop (reason, stopped_at, cause, merchant_id, stopped_by, reason_code, reference) \
                     VALUES ($1, now(), 'STAFF', $2::bigint, $3, $4, $5) ON CONFLICT DO NOTHING RETURNING ",
                    stop_columns!()
                ))
                .bind(&reason.note)
                .bind(merchant.map(MembershipId::number))
                .bind(&reason.staff)
                .bind(reason.code.as_str())
                .bind(&reason.reference),
            )
            .await?
            .as_ref()
            .map(payout_stop)
            .transpose()?;
        if stopped.is_some() && merchant.is_none() {
            self.payouts_stopped.set(1);
        }
        Ok(stopped)
    }

    async fn lift(
        &self,
        merchant: Option<&MembershipId>,
        lifted_by: &str,
        reason: &str,
    ) -> Result<Option<PayoutStop>, StoreFailed> {
        let lifted = self
            .row(
                sqlx::query(concat!(
                    "UPDATE payout_stop SET lifted_by = $1, lift_reason = $2, lifted_at = now() \
                     WHERE lifted_at IS NULL AND merchant_id IS NOT DISTINCT FROM $3::bigint \
                     RETURNING ",
                    stop_columns!()
                ))
                .bind(lifted_by)
                .bind(reason)
                .bind(merchant.map(MembershipId::number)),
            )
            .await?
            .as_ref()
            .map(payout_stop)
            .transpose()?;
        if merchant.is_none() {
            self.payouts_stopped.set(0);
        }
        Ok(lifted)
    }
}
