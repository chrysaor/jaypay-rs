use jaypay_business_zone::BusinessZone;
use jaypay_common::{database::Database, metrics::Gauge};
use sqlx::{Row, migrate::Migrator, postgres::PgRow};
use tracing::error;

use crate::{
    adapter::metrics::{MerchantReconciliationGauges, UnpaidGauges},
    application::{StoreFailed, Swept},
    domain::{
        Charge, Currency, FeeRate, MembershipId, MerchantPayouts, NewPayment, OrderId, Payment,
        PaymentMethod, PaymentStatus, Price, Refunded, RequestId, SettlementHold, StartedPayout,
        UnpaidReason,
    },
};

mod authority;
mod exports;
pub use exports::PAYOUTS_SELECTED;
mod public_ids;
mod webhooks;

pub use batches::MERCHANTS_DUE;
pub use payments::RECEIVED_BY_A_MERCHANT;
pub use payouts::{
    OLD_PAYOUTS_OF_A_MERCHANT, OLD_PAYOUTS_OF_A_STATUS, PAID_AND_NOT_PAID_OUT, UNPAID_COUNTED,
    UNPAID_PAGE,
};
pub use public_ids::PublicIdFill;
pub use reconciliations::PAYMENT_BOOKS;
pub use refunds::{
    DISCARD_THE_QUOTE_OF_NO_BATCH, QUOTE_OF_A_PAYMENT_THAT_WAS_PAID_OUT, WHAT_PROVES_THE_QUOTE,
};
pub use webhooks::{WebhookFanOut, merchant_webhook_key};

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

pub const PAYOUTS_STOPPED: &str = "jaypay_settlement_payouts_stopped";
pub const PAYOUTS_STOPPED_HELP: &str = "1 while a block of every merchant is open in money-service or its payout control was not read, so settlement starts no new payout, 0 while it starts them";

macro_rules! columns {
    () => {
        "payment_id, public_id, request_id, request_membership_id, franchise_id, request_price, fee_rate_basis_points, \
         fee, payout, payment_status, requested_at, approved_at, sweep_attempts, refunded_amount, \
         refunded_fee, refund_count, payout_owed, payout_offset, payout_quote, payout_fee, order_id, \
         payment_method, currency"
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

macro_rules! refund_open {
    () => {
        "(payment.payout_owed IS NULL AND (EXISTS (SELECT 1 FROM refund \
         WHERE refund.payment_id = payment.payment_id \
           AND refund.refund_status IN ('REQUESTED', 'AWAITING_APPROVAL')) \
         OR EXISTS (SELECT 1 FROM refund WHERE refund.merchant_id = payment.franchise_id AND refund.after_payout \
           AND refund.refund_status IN ('REQUESTED', 'AWAITING_APPROVAL'))))"
    };
}

macro_rules! owed_to_merchant {
    ($merchant:literal) => {
        concat!(
            "(SELECT coalesce(sum(owing.payout - owing.refunded_amount + owing.refunded_fee), 0) \
             FROM payment owing WHERE owing.franchise_id = ",
            $merchant,
            " AND owing.payment_status = 'PAID' AND owing.payout_owed IS NULL \
               AND owing.payout - owing.refunded_amount + owing.refunded_fee > 0)"
        )
    };
}

macro_rules! merchant_stop_named {
    ($merchant:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM payout_block_read block WHERE block.merchant_number = ",
            $merchant,
            ")"
        )
    };
}

macro_rules! refunded_after_payout {
    ($merchant:literal, $statuses:literal) => {
        concat!(
            "(SELECT coalesce(sum(owed.merchant_share), 0) FROM refund owed \
              WHERE owed.merchant_id = ",
            $merchant,
            " AND owed.after_payout AND owed.refund_status IN ",
            $statuses,
            ")"
        )
    };
}

macro_rules! owed_by_merchant {
    ($merchant:literal, $statuses:literal) => {
        concat!(
            "(",
            refunded_after_payout!($merchant, $statuses),
            " - (SELECT coalesce(sum(kept.payout_offset), 0) FROM payment kept \
              WHERE kept.franchise_id = ",
            $merchant,
            " AND kept.payout_offset IS NOT NULL))"
        )
    };
}

macro_rules! balance_negative_of_an_unpaid_payment {
    () => {
        concat!(
            "(payment.payout_owed IS NULL AND payment.franchise_id IN \
             (SELECT waiting.franchise_id FROM payment waiting \
              WHERE waiting.payment_status = 'PAID' AND waiting.payout_owed IS NULL \
                AND waiting.payout - waiting.refunded_amount + waiting.refunded_fee > 0 \
                AND EXISTS (SELECT 1 FROM refund \
                            WHERE refund.merchant_id = waiting.franchise_id AND refund.after_payout) \
              GROUP BY waiting.franchise_id \
              HAVING CASE WHEN sum(waiting.payout - waiting.refunded_amount + waiting.refunded_fee) < ",
            refunded_after_payout!(
                "waiting.franchise_id",
                "('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED')"
            ),
            " THEN sum(waiting.payout - waiting.refunded_amount + waiting.refunded_fee) < ",
            owed_by_merchant!(
                "waiting.franchise_id",
                "('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED')"
            ),
            " ELSE false END))"
        )
    };
}

macro_rules! merchant_is_paid {
    ($merchant:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM merchant JOIN merchant_admission USING (merchant_id) \
             WHERE merchant.merchant_id = ",
            $merchant,
            " AND merchant.merchant_status = 'ACTIVE')"
        )
    };
}

macro_rules! payable_where {
    () => {
        concat!(
            "payment_status = 'PAID' \
             AND settlement_hold IS DISTINCT FROM 'ENTRY_NOT_POSTABLE' \
             AND (payout_owed IS NOT NULL OR payout - refunded_amount + refunded_fee > 0) \
             AND ",
            merchant_is_paid!("payment.franchise_id"),
            " AND NOT ",
            merchant_mismatched!("payment.franchise_id"),
            " AND NOT ",
            refund_open!(),
            " AND NOT ",
            balance_negative_of_an_unpaid_payment!()
        )
    };
}

macro_rules! quoted_outside_the_batches {
    () => {
        "(payment.payment_status = 'PAID' AND payment.payout_owed IS NOT NULL \
          AND NOT EXISTS (SELECT 1 FROM payout_preparation started \
                          WHERE started.payment_id = payment.payment_id AND started.claimed_at IS NULL \
                            AND started.batch_source IS NOT NULL) \
          AND NOT EXISTS (SELECT 1 FROM payout_batch_payment linked \
                          WHERE linked.payment_id = payment.payment_id))"
    };
}

macro_rules! linked_to_a_batch {
    ($state:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM payout_batch_payment linked JOIN payout_batch USING (batch_id) \
                     WHERE linked.payment_id = payment.payment_id AND ",
            $state,
            ")"
        )
    };
}

mod batches;
mod merchants;
mod payments;
mod payouts;
mod reconciliations;
mod refunds;

pub struct PgStore {
    database: Database,
    payouts_stopped: Gauge,
    unpaid: UnpaidGauges,
    reconciliation: MerchantReconciliationGauges,
    zone: BusinessZone,
    executor: String,
}

impl PgStore {
    pub fn new(
        database: Database,
        payouts_stopped: Gauge,
        unpaid: UnpaidGauges,
        reconciliation: MerchantReconciliationGauges,
        zone: BusinessZone,
    ) -> Self {
        Self {
            database,
            payouts_stopped,
            unpaid,
            reconciliation,
            zone,
            executor: format!(
                "{}/{}",
                std::env::var("HOSTNAME").unwrap_or_else(|_| "payment-service".to_owned()),
                uuid::Uuid::now_v7()
            ),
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
}

type SqlQuery<'q> = sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>;

fn failed(failure: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&failure);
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

fn swept(rows: &[PgRow]) -> Result<Vec<Swept>, StoreFailed> {
    rows.iter()
        .map(|row| {
            Ok(Swept {
                payment: payment(row)?,
                attempt: row.try_get("sweep_attempts").map_err(failed)?,
                close_unfinished: row.try_get("close_unfinished").map_err(failed)?,
            })
        })
        .collect()
}

fn currency(row: &PgRow) -> Result<Currency, StoreFailed> {
    let named: String = row.try_get("currency").map_err(failed)?;
    Currency::parse(&named).ok_or_else(|| unreadable("currency"))
}

fn payment(row: &PgRow) -> Result<Payment, StoreFailed> {
    let text = |column: &str| row.try_get::<String, _>(column).map_err(failed);
    let whole = |column: &str| row.try_get::<i64, _>(column).map_err(failed);
    Ok(Payment {
        id: whole("payment_id")?,
        public_id: row.try_get("public_id").map_err(failed)?,
        request: NewPayment {
            request_id: RequestId::parse(&text("request_id")?)
                .ok_or_else(|| unreadable("request_id"))?,
            payer: member(row, "request_membership_id")?,
            merchant: member(row, "franchise_id")?,
            price: Price::new(whole("request_price")?)
                .ok_or_else(|| unreadable("request_price"))?,
            currency: currency(row)?,
            method: PaymentMethod::parse(&text("payment_method")?)
                .ok_or_else(|| unreadable("payment_method"))?,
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
        refunded: Refunded {
            amount: whole("refunded_amount")?,
            fee: whole("refunded_fee")?,
            count: row.try_get("refund_count").map_err(failed)?,
        },
        payout: row
            .try_get::<Option<i64>, _>("payout_owed")
            .map_err(failed)?
            .map(|owed| {
                Ok::<_, StoreFailed>(StartedPayout {
                    owed,
                    offset: row
                        .try_get::<Option<i64>, _>("payout_offset")
                        .map_err(failed)?
                        .unwrap_or(0),
                    quote: row.try_get("payout_quote").map_err(failed)?,
                    fee: row.try_get("payout_fee").map_err(failed)?,
                })
            })
            .transpose()?,
        order_id: order_id(row)?,
        sweep_attempts: row.try_get("sweep_attempts").map_err(failed)?,
    })
}

type Transaction<'t> = sqlx::Transaction<'t, sqlx::Postgres>;

fn waiting(row: &PgRow) -> Result<UnpaidReason, StoreFailed> {
    if row
        .try_get::<bool, _>("quoted_outside_the_batches")
        .map_err(failed)?
    {
        return Ok(UnpaidReason::QuotedOutsideTheBatches);
    }
    let merchant_is_paid: bool = row.try_get("merchant_is_paid").map_err(failed)?;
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
    let refund_open: bool = row.try_get("refund_open").map_err(failed)?;
    let balance_negative: bool = row.try_get("balance_negative").map_err(failed)?;
    let prepared: bool = row.try_get("prepared").map_err(failed)?;
    Ok(
        match UnpaidReason::of_merchant(merchant_is_paid || prepared, merchant, hold) {
            UnpaidReason::MerchantSwitchedOff => UnpaidReason::MerchantSwitchedOff,
            UnpaidReason::MerchantNotReconciled => UnpaidReason::MerchantNotReconciled,
            _ if refund_open => UnpaidReason::RefundInProgress,
            _ if balance_negative => UnpaidReason::MerchantBalanceNegative,
            UnpaidReason::NotTried if prepared => UnpaidReason::PayoutUnconfirmed,
            reason => reason,
        },
    )
}

fn order_id(row: &PgRow) -> Result<Option<OrderId>, StoreFailed> {
    row.try_get::<Option<String>, _>("order_id")
        .map_err(failed)?
        .map(|order_id| OrderId::parse(&order_id).ok_or_else(|| unreadable("order_id")))
        .transpose()
}
