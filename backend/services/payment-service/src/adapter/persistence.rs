use std::time::Duration;

use jaypay_common::{approval_book::carried_out_in, database::Database, metrics::Gauge};
use jaypay_id::{PaymentPublicId, PayoutPublicId, RefundPublicId};
use sqlx::{Row, migrate::Migrator, postgres::PgRow};
use time::OffsetDateTime;
use tracing::{error, info};

use crate::{
    adapter::metrics::{MerchantReconciliationGauges, UnpaidGauges},
    application::{
        Admitted, ApiKeys, Claimed, MerchantReconciliations, Merchants, Payments, Payouts,
        REFUND_CLOSE_STARTED, RefundActed, Refunds, Sessions, StaffRefundAction, StoreFailed,
        Swept,
    },
    domain::{
        Admission, AdmissionRequest, BankAccount, BankAnswer, BankRefusal, BatchPayout, Bucket,
        BusinessNumber, ChangedBy, Charge, CheckoutSession, CloseOutcome, CoveredPayment, ENROLLED,
        ENROLLED_REASON, Equation, FeeRate, FirstPayoutAccount, IssuedKey, KeyAction, KeyChange,
        KeyDigest, LastPayout, MembershipId, Merchant, MerchantPayments, MerchantPayout,
        MerchantPayouts, MerchantReconciliation, MerchantStanding, MerchantStatus, Mismatch,
        NewPayment, NewPayoutAccountNeeded, NewSession, OrderId, PaidTwice, Payment, PaymentBooks,
        PaymentStatus, Payout, PayoutAccountId, PayoutAttempt, PayoutSituation, PayoutStatus,
        PayoutsToHandle, Period, Price, QuoteDiscard, Reason, ReceivedFilter, ReceivedPayment,
        ReconcileEvery, ReconcileSchedule, RecordedChange, RepresentativeName, RequestId,
        ReturnUrl, ReturnWalkPlace, ReturnsTold, Sales, ScheduleChange, SessionId, SettlementHold,
        StatisticsUnit, StoredMismatch, Term, TermChange, TimeZoneName, UnpaidPayment,
        UnpaidReason, ledger_check::cut, payout_batch::BatchOutcome, payout_day::PayoutsDue,
        unpaid_by_reason,
    },
    domain::{
        ApprovalDecision, ApprovalReason, DebitVoiding, KeyHolder, KeyScope, ReasonCode,
        RefundControlChange, RefundControls, RefundUsage,
    },
    domain::{
        AskedRefund, NegativeBalance, OpenRefunds, REFUNDS_SENT_BEFORE_LISTED, Refund, RefundAsked,
        RefundAttempt, RefundDispatch, RefundLedgerAnswer, RefundPolicy, RefundReason,
        RefundRefusal, RefundSplit, RefundStatus, Refunded, Requester, StartedPayout,
    },
};

mod authority;
mod exports;
mod old_sender;
mod public_ids;
mod webhooks;

pub use authority::left_for_the_release_before;
pub use batches::MERCHANTS_DUE;
pub use old_sender::left_by_the_old_sender;
pub use public_ids::PublicIdFill;
pub use webhooks::{WebhookFanOut, merchant_webhook_key};

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

pub const PAYOUTS_STOPPED: &str = "jaypay_settlement_payouts_stopped";
pub const PAYOUTS_STOPPED_HELP: &str = "1 while a block of every merchant is open in money-service or its payout control was not read, so settlement starts no new payout, 0 while it starts them";

macro_rules! sales_figures {
    () => {
        "count(*) FILTER (WHERE payment_status IN ('PAID', 'SETTLED')) AS count, \
         coalesce(sum(request_price) FILTER (WHERE payment_status IN ('PAID', 'SETTLED')), 0)::bigint AS sales, \
         coalesce(sum(refunded_amount) FILTER (WHERE payment_status IN ('PAID', 'SETTLED')), 0)::bigint AS refunds, \
         coalesce(sum(fee - refunded_fee) FILTER (WHERE payment_status IN ('PAID', 'SETTLED')), 0)::bigint AS fees, \
         coalesce(sum(fee) FILTER (WHERE payment_status IN ('PAID', 'SETTLED')), 0)::bigint AS gross_fees, \
         coalesce(sum(sent) FILTER (WHERE payment_status = 'SETTLED'), 0)::bigint AS paid_out, \
         coalesce(sum(sent) FILTER (WHERE payment_status = 'PAID'), 0)::bigint AS not_paid_out, \
         coalesce(sum(after_shares - coalesce(payout_offset, 0)) \
                  FILTER (WHERE payment_status IN ('PAID', 'SETTLED')), 0)::bigint AS receivable, \
         count(*) AS payments, \
         count(*) FILTER (WHERE payment_status = 'FAILED') AS failed, \
         count(*) FILTER (WHERE payment_status = 'PAID') AS waiting_for_payout, \
         count(*) FILTER (WHERE timed) AS timed_payouts, \
         coalesce(sum(floor(extract(epoch FROM settled_at - approved_at))) FILTER (WHERE timed), 0)::bigint \
             AS seconds_to_payout"
    };
}

macro_rules! sales_of_the_merchant {
    () => {
        " FROM (SELECT payment.*, \
                coalesce(payout_owed - payout_offset, payout - refunded_amount + refunded_fee) AS sent, \
                coalesce((SELECT sum(merchant_share) FROM refund \
                          WHERE refund.payment_id = payment.payment_id AND refund.after_payout \
                            AND refund.refund_status <> 'REFUSED'), 0) AS after_shares, \
                (payment_status = 'SETTLED' AND settled_at IS NOT NULL AND approved_at IS NOT NULL \
                 AND settled_at >= approved_at) AS timed \
              FROM payment WHERE franchise_id = $1 \
                AND ($2::timestamptz IS NULL OR requested_at >= $2) \
                AND ($3::timestamptz IS NULL OR requested_at < $3)) payment"
    };
}

fn sales_of(row: &PgRow) -> Result<Sales, StoreFailed> {
    let whole = |column: &str| row.try_get::<i64, _>(column).map_err(failed);
    Ok(Sales {
        count: whole("count")?,
        sales: whole("sales")?,
        refunds: whole("refunds")?,
        fees: whole("fees")?,
        gross_fees: whole("gross_fees")?,
        paid_out: whole("paid_out")?,
        not_paid_out: whole("not_paid_out")?,
        receivable: whole("receivable")?,
        payments: whole("payments")?,
        failed: whole("failed")?,
        waiting_for_payout: whole("waiting_for_payout")?,
        timed_payouts: whole("timed_payouts")?,
        seconds_to_payout: whole("seconds_to_payout")?,
    })
}

macro_rules! columns {
    () => {
        "payment_id, public_id, request_id, request_membership_id, franchise_id, request_price, fee_rate_basis_points, \
         fee, payout, payment_status, requested_at, approved_at, sweep_attempts, refunded_amount, \
         refunded_fee, refund_count, payout_owed, payout_offset, payout_quote, payout_fee, order_id"
    };
}

macro_rules! close_unfinished {
    () => {
        "coalesce((SELECT last.action = 'CLOSE' FROM review_action last \
                   WHERE last.payment_id = payment.payment_id AND last.action IN ('RETRY', 'CLOSE') \
                   ORDER BY last.action_id DESC LIMIT 1), false)"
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
           AND refund.refund_status IN ('REQUESTED', 'AWAITING_APPROVAL', 'NO_WALLET_TO_RECEIVE')) \
         OR EXISTS (SELECT 1 FROM refund WHERE refund.merchant_id = payment.franchise_id AND refund.after_payout \
           AND refund.refund_status IN ('REQUESTED', 'AWAITING_APPROVAL', 'NO_WALLET_TO_RECEIVE'))))"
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
                "('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED', 'NO_WALLET_TO_RECEIVE')"
            ),
            " THEN sum(waiting.payout - waiting.refunded_amount + waiting.refunded_fee) < ",
            owed_by_merchant!(
                "waiting.franchise_id",
                "('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED', 'NO_WALLET_TO_RECEIVE')"
            ),
            " ELSE false END))"
        )
    };
}

macro_rules! balance_negative_of_the_merchant {
    ($merchant:literal) => {
        concat!(
            "(payment.payout_owed IS NULL AND (SELECT CASE WHEN EXISTS (SELECT 1 FROM refund \
             WHERE refund.merchant_id = ",
            $merchant,
            " AND refund.after_payout) THEN ",
            owed_to_merchant!($merchant),
            " < ",
            owed_by_merchant!(
                $merchant,
                "('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED', 'NO_WALLET_TO_RECEIVE')"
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

macro_rules! discard_the_quote_where {
    ($never_tried:literal) => {
        concat!(
            "UPDATE payment SET payout_owed = NULL, payout_offset = NULL, payout_fee = NULL, \
                                payout_started_at = NULL, \
                                settlement_hold = CASE WHEN $2 AND settlement_hold = 'ENTRY_NOT_POSTABLE' THEN settlement_hold END, \
                                settlement_held_at = CASE WHEN $2 AND settlement_hold = 'ENTRY_NOT_POSTABLE' THEN settlement_held_at END, \
                                payout_stale_owed = payout_owed, payout_quote = payout_quote + 1 \
             WHERE payment_id = $1 AND payment_status = 'PAID' AND payout_owed IS NOT NULL \
               AND payout_posted_at IS NULL AND ($2 OR payout_stale_owed IS DISTINCT FROM payout_owed) \
               AND ",
            $never_tried,
            " AND NOT EXISTS (SELECT 1 FROM refund WHERE refund.payment_id = payment.payment_id \
                                AND refund.after_payout \
                                AND refund.refund_status IN ('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED', 'NO_WALLET_TO_RECEIVE') \
                                AND (NOT $2 OR refund.refund_status = 'SUCCEEDED' \
                                     OR refund.line_mode = 'LEGACY' \
                                     OR (refund.line_mode IS NULL AND refund.ledger_attempts > 0)))"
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

macro_rules! refund_columns {
    () => {
        "refund_id, refund.public_id, payment_id, merchant_id, payer_id, idempotency_key, asked_amount, \
         expected_refundable_amount, amount, fee_back, merchant_share, reason, memo, requester_kind, \
         requester, refund_status, refusal_reason, ledger_entry_key, requested_at, concluded_at, \
         sweep_attempts, after_payout, reference, approval_reason, ledger_defect_at, \
         (SELECT payment.order_id FROM payment WHERE payment.payment_id = refund.payment_id) AS order_id, \
         (SELECT payment.public_id FROM payment WHERE payment.payment_id = refund.payment_id) AS payment_public_id"
    };
}

macro_rules! select_refunds_where {
    ($condition:literal) => {
        concat!(
            "SELECT ",
            refund_columns!(),
            " FROM refund WHERE ",
            $condition
        )
    };
}

macro_rules! select_payouts_where {
    ($condition:literal) => {
        concat!(
            "SELECT payout.payout_id, payout.public_id, payout.merchant_id, payout.amount, payout.bank_name, \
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

macro_rules! select_batch_payouts_where {
    ($condition:literal) => {
        concat!(
            "SELECT batch_id, merchant_id, payout_day, amount, payments, made_at, \
             coalesce(outcome, 'OPEN') AS outcome, concluded_at, transaction_number, return_number, \
             named.payment_ids, named.payment_public_ids \
             FROM payout_batch CROSS JOIN LATERAL ( \
                 SELECT coalesce(array_agg(first.payment_id ORDER BY first.payment_id), '{}') AS payment_ids, \
                        coalesce(array_agg(first.public_id ORDER BY first.payment_id), '{}') AS payment_public_ids \
                 FROM (SELECT linked.payment_id, payment.public_id FROM payout_batch_payment linked \
                       JOIN payment USING (payment_id) WHERE linked.batch_id = payout_batch.batch_id \
                       ORDER BY linked.payment_id LIMIT $1) first) named WHERE ",
            $condition
        )
    };
}

macro_rules! bank_silent_since_close {
    () => {
        "coalesce(payout.payout_status = 'CLOSED_AS_NOT_PAID' AND payout.closed_without_the_bank \
                  AND payout.bank_answered_after_close_at IS NULL, false)"
    };
}

macro_rules! last_attempt_of_payment {
    () => {
        concat!(
            "SELECT payout_payment.attempt, payout.bank_name, payout.bank_account_number, payout.payout_status, ",
            bank_silent_since_close!(),
            " AS bank_silent_since_close \
             FROM payout_payment JOIN payout ON payout.payout_id = payout_payment.payout_id \
             WHERE payout_payment.payment_id = $1 \
             ORDER BY payout_payment.attempt DESC LIMIT 1"
        )
    };
}

macro_rules! answered_status {
    ($change:literal) => {
        concat!(
            "WITH changed AS (UPDATE payout SET ",
            $change,
            " WHERE request_id = $1 AND payout_status = ANY($2) RETURNING payout_status) \
             SELECT payout_status, true AS changed FROM changed UNION ALL \
             SELECT payout_status, false AS changed FROM payout WHERE request_id = $1 AND NOT EXISTS (SELECT 1 FROM changed)"
        )
    };
}

macro_rules! the_last_attempt_of_a_paid_payment {
    () => {
        "NOT EXISTS (SELECT 1 FROM payout_payment later \
                     WHERE later.payment_id = payout_payment.payment_id \
                       AND later.attempt > payout_payment.attempt) \
         AND EXISTS (SELECT 1 FROM payment \
                     WHERE payment.payment_id = payout_payment.payment_id \
                       AND payment.payment_status = 'PAID')"
    };
}

macro_rules! the_last_attempt_of_a_paid_payment_of_a_merchant_that_is_paid {
    () => {
        concat!(
            the_last_attempt_of_a_paid_payment!(),
            " AND EXISTS (SELECT 1 FROM payment \
                          WHERE payment.payment_id = payout_payment.payment_id AND ",
            merchant_is_paid!("payment.franchise_id"),
            ")"
        )
    };
}

macro_rules! change_columns {
    () => {
        "change_id, term, value_before, value_after, reason_code, reason, reference, staff, changed_at"
    };
}

macro_rules! key_columns {
    () => {
        "key_id, merchant_id, key_prefix, created_at, revoked_at, scopes"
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

mod batches;

pub struct PgStore {
    database: Database,
    payouts_stopped: Gauge,
    unpaid: UnpaidGauges,
    reconciliation: MerchantReconciliationGauges,
    payouts_due: PayoutsDue,
    executor: String,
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
            payouts_due: PayoutsDue::default(),
            executor: format!(
                "{}/{}",
                std::env::var("HOSTNAME").unwrap_or_else(|_| "payment-service".to_owned()),
                uuid::Uuid::now_v7()
            ),
        }
    }

    pub fn with_payouts_due(self, payouts_due: PayoutsDue) -> Self {
        Self {
            payouts_due,
            ..self
        }
    }

    async fn unpaid_rows(
        &self,
        after: Option<i64>,
        limit: Option<i64>,
    ) -> Result<Vec<UnpaidPayment>, StoreFailed> {
        self
            .rows(
                sqlx::query(concat!(
                "SELECT paid.*, payout.payout_status AS last_payout_status, ",
                bank_silent_since_close!(),
                " AS last_payout_bank_silent FROM (SELECT ",
                columns!(),
                ", settlement_hold, ",
                linked_to_a_batch!("(payout_batch.outcome IS NULL OR payout_batch.outcome = 'MOVED')"),
                " AS prepared, ",
                merchant_is_paid!("payment.franchise_id"),
                " AS merchant_is_paid, ",
                merchant_mismatched!("payment.franchise_id"),
                " AS merchant_held, ",
                merchant_stop_named!("payment.franchise_id"),
                " AS merchant_stopped, ",
                refund_open!(),
                " AS refund_open, ",
                balance_negative_of_an_unpaid_payment!(),
                " AS balance_negative, \
                 (SELECT payout_payment.payout_id FROM payout_payment \
                  WHERE payout_payment.payment_id = payment.payment_id \
                  ORDER BY payout_payment.attempt DESC LIMIT 1) AS last_payout_id \
                 FROM payment WHERE payment_status = 'PAID' \
                   AND ($1::bigint IS NULL OR payment.payment_id > $1) \
                   AND (payout_owed IS NOT NULL OR payout - refunded_amount + refunded_fee > 0)) paid \
                 LEFT JOIN payout ON payout.payout_id = paid.last_payout_id \
                 ORDER BY paid.payment_id LIMIT $2"
                ))
                .bind(after)
                .bind(limit),
            )
            .await?
            .iter()
            .map(unpaid_payment)
            .collect()
    }

    async fn open_mismatches(
        &self,
        merchant: Option<&MembershipId>,
        limit: Option<i64>,
    ) -> Result<Vec<StoredMismatch>, StoreFailed> {
        self.rows(
            sqlx::query(
                "SELECT mismatch_id, merchant_id, equation, expected, in_flight, found, given_up, \
                 first_seen_at, last_checked_at, resolved_at FROM merchant_reconciliation_mismatch \
                 WHERE resolved_at IS NULL AND ($1::bigint IS NULL OR merchant_id = $1) \
                 ORDER BY mismatch_id LIMIT $2",
            )
            .bind(merchant.map(MembershipId::number))
            .bind(limit),
        )
        .await?
        .iter()
        .map(|row| stored_mismatch(row).map_err(StoreFailed::from))
        .collect()
    }

    async fn negative_listed(
        &self,
        overdue_after: Duration,
        limit: Option<i64>,
    ) -> Result<Vec<NegativeBalance>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query(concat!(
            "WITH owing AS (SELECT merchant.merchant_id, ",
            owed_to_merchant!("merchant.merchant_id"),
            " < ",
            owed_by_merchant!(
                "merchant.merchant_id",
                "('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED', 'NO_WALLET_TO_RECEIVE')"
            ),
            " AS negative FROM merchant \
             WHERE merchant.negative_balance_since IS NOT NULL \
                OR EXISTS (SELECT 1 FROM refund WHERE refund.merchant_id = merchant.merchant_id \
                           AND refund.after_payout)) \
             UPDATE merchant SET negative_balance_since = CASE WHEN owing.negative THEN now() END \
             FROM owing WHERE owing.merchant_id = merchant.merchant_id \
               AND owing.negative <> (merchant.negative_balance_since IS NOT NULL)"
        ))
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let rows = sqlx::query(concat!(
            "SELECT merchant.merchant_id, merchant.negative_balance_since, ",
            owed_to_merchant!("merchant.merchant_id"),
            "::bigint AS owed, ",
            owed_by_merchant!(
                "merchant.merchant_id",
                "('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED', 'NO_WALLET_TO_RECEIVE')"
            ),
            "::bigint AS receivable, \
             merchant.negative_balance_since < now() - make_interval(secs => $1) AS overdue \
             FROM merchant WHERE merchant.negative_balance_since IS NOT NULL \
             ORDER BY merchant.negative_balance_since, merchant.merchant_id LIMIT $2"
        ))
        .bind(overdue_after.as_secs_f64())
        .bind(limit)
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        let negative = rows
            .iter()
            .map(|row| {
                Ok(NegativeBalance {
                    merchant: row.try_get("merchant_id").map_err(failed)?,
                    owed: row.try_get("owed").map_err(failed)?,
                    receivable: row.try_get("receivable").map_err(failed)?,
                    since: row.try_get("negative_balance_since").map_err(failed)?,
                    overdue: row.try_get("overdue").map_err(failed)?,
                })
            })
            .collect::<Result<Vec<_>, StoreFailed>>()?;
        Ok(negative)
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

fn refund(row: &PgRow) -> Result<Refund, StoreFailed> {
    let text = |column: &str| row.try_get::<String, _>(column).map_err(failed);
    let whole = |column: &str| row.try_get::<i64, _>(column).map_err(failed);
    let refusal = row
        .try_get::<Option<String>, _>("refusal_reason")
        .map_err(failed)?
        .map(|refusal| RefundRefusal::parse(&refusal).ok_or_else(|| unreadable("refusal_reason")))
        .transpose()?;
    Ok(Refund {
        id: whole("refund_id")?,
        public_id: row.try_get("public_id").map_err(failed)?,
        payment_id: whole("payment_id")?,
        payment_public_id: row.try_get("payment_public_id").map_err(failed)?,
        merchant: member(row, "merchant_id")?,
        payer: member(row, "payer_id")?,
        idempotency_key: text("idempotency_key")?,
        asked_amount: row.try_get("asked_amount").map_err(failed)?,
        expected_refundable: row.try_get("expected_refundable_amount").map_err(failed)?,
        split: RefundSplit {
            amount: whole("amount")?,
            fee_back: whole("fee_back")?,
            merchant_share: whole("merchant_share")?,
        },
        reason: RefundReason::parse(&text("reason")?).ok_or_else(|| unreadable("reason"))?,
        memo: row.try_get("memo").map_err(failed)?,
        requester: Requester::of(&text("requester_kind")?, text("requester")?)
            .ok_or_else(|| unreadable("requester_kind"))?,
        reference: row.try_get("reference").map_err(failed)?,
        status: RefundStatus::parse(&text("refund_status")?)
            .ok_or_else(|| unreadable("refund_status"))?,
        refusal,
        approval_reason: row
            .try_get::<Option<String>, _>("approval_reason")
            .map_err(failed)?
            .map(|reason| {
                ApprovalReason::parse(&reason).ok_or_else(|| unreadable("approval_reason"))
            })
            .transpose()?,
        after_payout: row.try_get("after_payout").map_err(failed)?,
        ledger_entry_key: row.try_get("ledger_entry_key").map_err(failed)?,
        requested_at: row.try_get("requested_at").map_err(failed)?,
        concluded_at: row.try_get("concluded_at").map_err(failed)?,
        sweep_attempts: row.try_get("sweep_attempts").map_err(failed)?,
        ledger_defect_at: row.try_get("ledger_defect_at").map_err(failed)?,
        order_id: order_id(row)?,
    })
}

type Transaction<'t> = sqlx::Transaction<'t, sqlx::Postgres>;

async fn keep_refund_action(
    connection: &mut sqlx::PgConnection,
    held: &Refund,
    action: &str,
    reason: &Reason,
) -> Result<(), StoreFailed> {
    sqlx::query(
        "INSERT INTO review_action \
         (payment_id, refund_id, action, status_before, reason_code, reason, reference, staff) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(held.payment_id)
    .bind(held.id)
    .bind(action)
    .bind(held.status.as_str())
    .bind(reason.code.as_str())
    .bind(&reason.note)
    .bind(&reason.reference)
    .bind(&reason.staff)
    .execute(connection)
    .await
    .map(drop)
    .map_err(failed)
}

async fn lock_payment_of_refund(
    transaction: &mut Transaction<'_>,
    refund_id: i64,
) -> Result<Option<Refund>, StoreFailed> {
    let locked = sqlx::query(
        "SELECT payment_id FROM payment \
         WHERE payment_id = (SELECT payment_id FROM refund WHERE refund_id = $1) FOR UPDATE",
    )
    .bind(refund_id)
    .fetch_optional(&mut **transaction)
    .await
    .map_err(failed)?;
    if locked.is_none() {
        return Ok(None);
    }
    sqlx::query(concat!(
        select_refunds_where!("refund_id = $1"),
        " FOR UPDATE"
    ))
    .bind(refund_id)
    .fetch_optional(&mut **transaction)
    .await
    .map_err(failed)?
    .as_ref()
    .map(refund)
    .transpose()
}

async fn compare_the_payout_with_the_ledger(
    transaction: &mut Transaction<'_>,
    payment_id: i64,
) -> Result<(), StoreFailed> {
    sqlx::query(
        "INSERT INTO payment_ledger_late_payout (payment_id) VALUES ($1) ON CONFLICT DO NOTHING",
    )
    .bind(payment_id)
    .execute(&mut **transaction)
    .await
    .map_err(failed)?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuoteDroppedFor {
    StaleAnswer,
    RefundBeforeThePayout,
}

async fn discard_the_quote(
    transaction: &mut Transaction<'_>,
    payment_id: i64,
    dropped_for: QuoteDroppedFor,
) -> Result<bool, StoreFailed> {
    let by_refund = dropped_for == QuoteDroppedFor::RefundBeforeThePayout;
    let of_the_batches: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM payout_preparation \
                        WHERE payment_id = $1 AND claimed_at IS NULL AND batch_source IS NOT NULL)",
    )
    .bind(payment_id)
    .fetch_one(&mut **transaction)
    .await
    .map_err(failed)?;
    let discarded = sqlx::query(if of_the_batches {
        discard_the_quote_where!(
            "EXISTS (SELECT 1 FROM payout_preparation started \
                     WHERE started.payment_id = payment.payment_id AND started.claimed_at IS NULL \
                       AND started.batch_source IN ('QUOTE', 'RAISE'))"
        )
    } else {
        discard_the_quote_where!(
            "NOT EXISTS (SELECT 1 FROM payout_payment WHERE payout_payment.payment_id = payment.payment_id)"
        )
    })
    .bind(payment_id)
    .bind(by_refund)
    .execute(&mut **transaction)
    .await
    .map(|done| done.rows_affected() == 1)
    .map_err(failed)?;
    if discarded && by_refund {
        sqlx::query(
            "UPDATE refund SET after_payout = false \
             WHERE payment_id = $1 AND after_payout \
               AND refund_status IN ('REQUESTED', 'AWAITING_APPROVAL', 'NO_WALLET_TO_RECEIVE')",
        )
        .bind(payment_id)
        .execute(&mut **transaction)
        .await
        .map_err(failed)?;
    }
    Ok(discarded)
}

async fn drop_the_quote_the_ledger_does_not_hold(
    transaction: &mut Transaction<'_>,
    refund: &Refund,
) -> Result<(), StoreFailed> {
    if discard_the_quote(
        transaction,
        refund.payment_id,
        QuoteDroppedFor::RefundBeforeThePayout,
    )
    .await?
    {
        return Ok(());
    }
    let (status, quoted, proven): (String, bool, bool) = sqlx::query_as(
        "SELECT payment_status, payout_owed IS NOT NULL, \
                payment_status = 'SETTLED' OR payout_posted_at IS NOT NULL \
                OR EXISTS (SELECT 1 FROM payout_payment WHERE payout_payment.payment_id = payment.payment_id) \
                OR EXISTS (SELECT 1 FROM refund WHERE refund.payment_id = payment.payment_id \
                             AND refund.after_payout AND refund.refund_status = 'SUCCEEDED') \
         FROM payment WHERE payment_id = $1",
    )
    .bind(refund.payment_id)
    .fetch_one(&mut **transaction)
    .await
    .map_err(failed)?;
    if !quoted && !proven {
        return Ok(());
    }
    if !proven {
        info!(
            payment_id = refund.payment_id,
            refund_id = refund.id,
            "The ledger recorded refund {} of payment {} as one before the payout, and the quote of that payout is kept for now, because another refund that was sent with the side this service chose counts on it",
            refund.id,
            refund.payment_id
        );
        return Ok(());
    }
    hold_for_the_side_of_a_refund(transaction, refund.payment_id).await?;
    error!(
        payment_id = refund.payment_id,
        refund_id = refund.id,
        payment_status = status,
        "The ledger recorded refund {} of payment {} as one before the payout, although here the ledger answered that payout as recorded, the bank was asked for it, the payment is settled or an earlier refund is kept as one after it, so nothing of the payout is changed, the payment is held when it is not settled, and a person looks",
        refund.id,
        refund.payment_id
    );
    Ok(())
}

async fn hold_for_the_side_of_a_refund(
    transaction: &mut Transaction<'_>,
    payment_id: i64,
) -> Result<bool, StoreFailed> {
    sqlx::query(
        "UPDATE payment SET settlement_hold = $2, settlement_held_at = now() \
         WHERE payment_id = $1 AND payment_status = 'PAID' \
           AND settlement_hold IS DISTINCT FROM $2 AND settlement_hold IS DISTINCT FROM $3",
    )
    .bind(payment_id)
    .bind(SettlementHold::LedgerRefused.as_str())
    .bind(SettlementHold::EntryNotPostable.as_str())
    .execute(&mut **transaction)
    .await
    .map(|done| done.rows_affected() == 1)
    .map_err(failed)
}

async fn hold_the_payment_the_ledger_paid_out(
    transaction: &mut Transaction<'_>,
    refund: &Refund,
) -> Result<(), StoreFailed> {
    let held = hold_for_the_side_of_a_refund(transaction, refund.payment_id).await?;
    error!(
        payment_id = refund.payment_id,
        refund_id = refund.id,
        held,
        "The ledger recorded refund {} of payment {} as one after the payout, although it was asked as one before it, so the ledger holds a payout of that payment that this service did not count on, the payment is held when it is not settled, and a person looks",
        refund.id,
        refund.payment_id
    );
    Ok(())
}

async fn sent_before_the_turn(
    transaction: &mut Transaction<'_>,
    refund_id: i64,
) -> Result<bool, StoreFailed> {
    sqlx::query_scalar(
        "SELECT ledger_attempts > 0 AND line_mode IS DISTINCT FROM 'LEDGER' \
         FROM refund WHERE refund_id = $1",
    )
    .bind(refund_id)
    .fetch_one(&mut **transaction)
    .await
    .map_err(failed)
}

async fn give_back(transaction: &mut Transaction<'_>, held: &Refund) -> Result<(), StoreFailed> {
    sqlx::query(
        "UPDATE payment SET refunded_amount = refunded_amount - $2, \
         refunded_fee = refunded_fee - $3, refund_count = refund_count - 1 \
         WHERE payment_id = $1",
    )
    .bind(held.payment_id)
    .bind(held.split.amount)
    .bind(held.split.fee_back)
    .execute(&mut **transaction)
    .await
    .map_err(failed)?;
    Ok(())
}

async fn of_the_latest_attempt(
    mut transaction: Transaction<'_>,
    held: Refund,
    query: SqlQuery<'_>,
) -> Result<Option<(Refund, bool)>, StoreFailed> {
    let Some(changed) = query
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
    else {
        return Ok(Some((held, false)));
    };
    transaction.commit().await.map_err(failed)?;
    Ok(Some((refund(&changed)?, false)))
}

async fn refund_moved(
    transaction: &mut Transaction<'_>,
    query: SqlQuery<'_>,
) -> Result<Refund, StoreFailed> {
    query
        .fetch_optional(&mut **transaction)
        .await
        .map_err(failed)?
        .as_ref()
        .map(refund)
        .transpose()?
        .ok_or_else(|| unreadable("refund_id"))
}

fn payout_status(row: &PgRow, column: &str) -> Result<Option<PayoutStatus>, StoreFailed> {
    row.try_get::<Option<String>, _>(column)
        .map_err(failed)?
        .map(|status| PayoutStatus::parse(&status).ok_or_else(|| unreadable(column)))
        .transpose()
}

fn unpaid_payment(row: &PgRow) -> Result<UnpaidPayment, StoreFailed> {
    let (reason, last_payout) = waiting(row)?;
    let prepared: bool = row.try_get("prepared").map_err(failed)?;
    Ok(UnpaidPayment {
        payment: payment(row)?,
        reason,
        last_payout,
        payout_prepared: prepared,
    })
}

type PayoutIdAndStatus = Option<(i64, PayoutStatus)>;

fn waiting(row: &PgRow) -> Result<(UnpaidReason, PayoutIdAndStatus), StoreFailed> {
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
    let last_payout_id: Option<i64> = row.try_get("last_payout_id").map_err(failed)?;
    let last_payout = last_payout_id.zip(payout_status(row, "last_payout_status")?);
    let bank_silent_since_close: bool = row.try_get("last_payout_bank_silent").map_err(failed)?;
    let refund_open: bool = row.try_get("refund_open").map_err(failed)?;
    let balance_negative: bool = row.try_get("balance_negative").map_err(failed)?;
    let prepared: bool = row.try_get("prepared").map_err(failed)?;
    let prepared_without_a_payout = prepared && last_payout.is_none();
    let reason = match UnpaidReason::of_merchant(
        merchant_is_paid || prepared_without_a_payout,
        merchant,
        last_payout.map(|(_, status)| LastPayout {
            status,
            bank_silent_since_close,
        }),
        hold,
    ) {
        UnpaidReason::MerchantSwitchedOff => UnpaidReason::MerchantSwitchedOff,
        UnpaidReason::MerchantNotReconciled => UnpaidReason::MerchantNotReconciled,
        _ if refund_open => UnpaidReason::RefundInProgress,
        _ if balance_negative => UnpaidReason::MerchantBalanceNegative,
        UnpaidReason::NotTried | UnpaidReason::PayoutRefused | UnpaidReason::PayoutNotSent
            if prepared =>
        {
            UnpaidReason::PayoutUnconfirmed
        }
        reason => reason,
    };
    Ok((reason, last_payout))
}

fn order_id(row: &PgRow) -> Result<Option<OrderId>, StoreFailed> {
    row.try_get::<Option<String>, _>("order_id")
        .map_err(failed)?
        .map(|order_id| OrderId::parse(&order_id).ok_or_else(|| unreadable("order_id")))
        .transpose()
}

fn received_payment(row: &PgRow) -> Result<ReceivedPayment, StoreFailed> {
    let payment = payment(row)?;
    let unpaid = if payment.status == PaymentStatus::Paid {
        Some(waiting(row)?.0)
    } else {
        None
    };
    Ok(ReceivedPayment {
        payment,
        unpaid,
        payout_returned: row.try_get("payout_returned").map_err(failed)?,
    })
}

fn merchant_payout(row: &PgRow) -> Result<MerchantPayout, StoreFailed> {
    let payment_ids: Vec<i64> = row.try_get("payment_ids").map_err(failed)?;
    let attempts: Vec<i32> = row.try_get("attempts").map_err(failed)?;
    Ok(MerchantPayout {
        id: row.try_get("payout_id").map_err(failed)?,
        public_id: row.try_get("public_id").map_err(failed)?,
        request_id: row.try_get("request_id").map_err(failed)?,
        amount: row.try_get("amount").map_err(failed)?,
        account: BankAccount {
            bank_name: row.try_get("bank_name").map_err(failed)?,
            account_number: row.try_get("bank_account_number").map_err(failed)?,
        },
        status: payout_status(row, "payout_status")?.ok_or_else(|| unreadable("payout_status"))?,
        bank_silent_since_close: row.try_get("bank_silent_since_close").map_err(failed)?,
        refusal_code: row.try_get("refusal_code").map_err(failed)?,
        requested_at: row.try_get("requested_at").map_err(failed)?,
        answered_at: row.try_get("answered_at").map_err(failed)?,
        payments: payment_ids
            .into_iter()
            .zip(public_ids(row)?)
            .zip(attempts)
            .map(|((id, public_id), attempt)| CoveredPayment {
                id,
                public_id,
                attempt,
            })
            .collect(),
    })
}

fn public_ids(row: &PgRow) -> Result<Vec<Option<PaymentPublicId>>, StoreFailed> {
    row.try_get::<Vec<Option<uuid::Uuid>>, _>("payment_public_ids")
        .map_err(failed)?
        .into_iter()
        .map(|uuid| {
            uuid.map(PaymentPublicId::try_from)
                .transpose()
                .map_err(|_| unreadable("payment_public_ids"))
        })
        .collect()
}

fn batch_payout(row: &PgRow) -> Result<BatchPayout, StoreFailed> {
    let payment_ids: Vec<i64> = row.try_get("payment_ids").map_err(failed)?;
    Ok(BatchPayout {
        batch: batches::batch(row)?,
        outcome: BatchOutcome::named(
            &row.try_get::<String, _>("outcome").map_err(failed)?,
            row.try_get("transaction_number").map_err(failed)?,
            row.try_get("return_number").map_err(failed)?,
        )
        .ok_or_else(|| unreadable("outcome"))?,
        concluded_at: row.try_get("concluded_at").map_err(failed)?,
        first_payments: payment_ids.into_iter().zip(public_ids(row)?).collect(),
    })
}

fn payout(row: &PgRow) -> Result<Payout, StoreFailed> {
    let payment_status: String = row.try_get("payment_status").map_err(failed)?;
    Ok(Payout {
        id: row.try_get("payout_id").map_err(failed)?,
        public_id: row.try_get("public_id").map_err(failed)?,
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

#[derive(Default)]
struct Closed {
    outcome: Option<CloseOutcome>,
    approval: Option<i64>,
}

async fn insert_action(
    transaction: &mut sqlx::PgConnection,
    payment_id: i64,
    payout_id: Option<i64>,
    action: &str,
    status_before: &str,
    reason: &Reason,
    closed: Option<Closed>,
) -> Result<(), StoreFailed> {
    let Closed { outcome, approval } = closed.unwrap_or_default();
    sqlx::query(
        "INSERT INTO review_action \
         (payment_id, payout_id, action, status_before, reason_code, reason, reference, staff, outcome, approval_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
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
    .bind(approval)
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

const BUSINESS_NUMBER_OF_ONE_MERCHANT: &str = "merchant_admission_business_number_of_one_merchant";

fn admission(row: &PgRow) -> Result<Admission, StoreFailed> {
    let business_number: String = row.try_get("business_number").map_err(failed)?;
    let representative_name: String = row.try_get("representative_name").map_err(failed)?;
    Ok(Admission {
        business_number: BusinessNumber::parse(&business_number)
            .ok_or_else(|| unreadable("business_number"))?,
        representative_name: RepresentativeName::parse(&representative_name)
            .ok_or_else(|| unreadable("representative_name"))?,
        account_registration: row.try_get("account_registration").map_err(failed)?,
        terms_accepted_at: row.try_get("terms_accepted_at").map_err(failed)?,
        admitted_by: row.try_get("admitted_by").map_err(failed)?,
        admitted_at: row.try_get("admitted_at").map_err(failed)?,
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

fn issued_key(row: &PgRow) -> Result<IssuedKey, StoreFailed> {
    Ok(IssuedKey {
        id: row.try_get("key_id").map_err(failed)?,
        merchant: member(row, "merchant_id")?,
        prefix: row.try_get("key_prefix").map_err(failed)?,
        scopes: scopes(row)?,
        created_at: row.try_get("created_at").map_err(failed)?,
        revoked_at: row.try_get("revoked_at").map_err(failed)?,
    })
}

fn scopes(row: &PgRow) -> Result<Vec<KeyScope>, StoreFailed> {
    row.try_get::<Vec<String>, _>("scopes")
        .map_err(failed)?
        .iter()
        .map(|scope| KeyScope::parse(scope).ok_or_else(|| unreadable("scopes")))
        .collect()
}

fn refund_controls(row: Option<&PgRow>) -> Result<RefundControls, StoreFailed> {
    let Some(row) = row else {
        return Ok(RefundControls::default());
    };
    Ok(RefundControls {
        refunds_enabled: row.try_get("refunds_enabled").map_err(failed)?,
        daily_amount_limit: row.try_get("daily_amount_limit").map_err(failed)?,
        daily_count_limit: row.try_get("daily_count_limit").map_err(failed)?,
    })
}

fn refund_control_change(row: &PgRow) -> Result<RefundControlChange, StoreFailed> {
    let text = |column: &str| row.try_get::<String, _>(column).map_err(failed);
    Ok(RefundControlChange {
        id: row.try_get("change_id").map_err(failed)?,
        merchant: member(row, "merchant_id")?,
        before: RefundControls {
            refunds_enabled: row.try_get("refunds_enabled_before").map_err(failed)?,
            daily_amount_limit: row.try_get("daily_amount_limit_before").map_err(failed)?,
            daily_count_limit: row.try_get("daily_count_limit_before").map_err(failed)?,
        },
        controls: RefundControls {
            refunds_enabled: row.try_get("refunds_enabled").map_err(failed)?,
            daily_amount_limit: row.try_get("daily_amount_limit").map_err(failed)?,
            daily_count_limit: row.try_get("daily_count_limit").map_err(failed)?,
        },
        reason: Reason {
            code: ReasonCode::parse(&text("reason_code")?)
                .ok_or_else(|| unreadable("reason_code"))?,
            note: text("reason")?,
            reference: row.try_get("reference").map_err(failed)?,
            staff: row
                .try_get::<Option<String>, _>("staff")
                .map_err(failed)?
                .unwrap_or_default(),
        },
        changed_at: row.try_get("changed_at").map_err(failed)?,
    })
}

async fn controls_of(
    transaction: &mut Transaction<'_>,
    merchant: i64,
) -> Result<RefundControls, StoreFailed> {
    let row = sqlx::query(
        "SELECT refunds_enabled, daily_amount_limit, daily_count_limit \
         FROM merchant_refund_control WHERE merchant_id = $1",
    )
    .bind(merchant)
    .fetch_optional(&mut **transaction)
    .await
    .map_err(failed)?;
    refund_controls(row.as_ref())
}

async fn used_in_a_day(
    transaction: &mut Transaction<'_>,
    merchant: i64,
) -> Result<RefundUsage, StoreFailed> {
    let row = sqlx::query(
        "SELECT coalesce(sum(amount), 0)::bigint AS amount, count(*) AS count FROM refund \
         WHERE merchant_id = $1 AND requested_at > now() - interval '24 hours' \
           AND refund_status IN ('REQUESTED', 'SUCCEEDED', 'NO_WALLET_TO_RECEIVE')",
    )
    .bind(merchant)
    .fetch_one(&mut **transaction)
    .await
    .map_err(failed)?;
    Ok(RefundUsage {
        amount: row.try_get("amount").map_err(failed)?,
        count: row.try_get("count").map_err(failed)?,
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
        scopes: &[KeyScope],
        by: &ChangedBy,
    ) -> Result<IssuedKey, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let row = sqlx::query(concat!(
            "INSERT INTO merchant_api_key (merchant_id, key_prefix, key_hash, created_at, scopes) \
             VALUES ($1, $2, $3, now(), $4) RETURNING ",
            key_columns!()
        ))
        .bind(merchant.number())
        .bind(prefix)
        .bind(digest.as_bytes())
        .bind(
            scopes
                .iter()
                .map(|scope| scope.as_str())
                .collect::<Vec<_>>(),
        )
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

    async fn keys_before(
        &self,
        merchant: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<IssuedKey>, StoreFailed> {
        self.rows(
            sqlx::query(concat!(
                "SELECT ",
                key_columns!(),
                " FROM merchant_api_key WHERE merchant_id = $1 \
                 AND ($2::bigint IS NULL OR key_id < $2) ORDER BY key_id DESC LIMIT $3"
            ))
            .bind(merchant.number())
            .bind(before)
            .bind(limit),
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
        let mut transaction = self.database.begin().await.map_err(failed)?;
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

    async fn holder(&self, digest: &KeyDigest) -> Result<Option<KeyHolder>, StoreFailed> {
        self.row(
            sqlx::query(
                "SELECT merchant_id, scopes FROM merchant_api_key \
                 WHERE key_hash = $1 AND revoked_at IS NULL",
            )
            .bind(digest.as_bytes()),
        )
        .await?
        .as_ref()
        .map(|row| {
            Ok(KeyHolder {
                merchant: member(row, "merchant_id")?,
                scopes: scopes(row)?,
            })
        })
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

impl PgStore {
    async fn note_review(
        &self,
        id: i64,
        attempts: i32,
        reason: &Reason,
        action: &'static str,
        outcome: Option<&'static str>,
    ) -> Result<Option<Payment>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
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
             (payment_id, action, status_before, reason_code, reason, reference, staff, outcome) \
             VALUES ($1, $6, 'REQUESTED', $2, $3, $4, $5, $7)",
        )
        .bind(id)
        .bind(reason.code.as_str())
        .bind(&reason.note)
        .bind(&reason.reference)
        .bind(&reason.staff)
        .bind(action)
        .bind(outcome)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "UPDATE payment SET close_requested_at = CASE WHEN $2 = 'CLOSE' \
             THEN coalesce(close_requested_at, now()) END WHERE payment_id = $1",
        )
        .bind(id)
        .bind(action)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        payment(&row).map(Some)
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
    ) -> Result<Claimed, StoreFailed> {
        let stored_by_this_claim = self.changed(
            sqlx::query(
                "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
                 fee_rate_basis_points, fee, payout, payment_status, requested_at, public_id, order_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, 'REQUESTED', now(), $8, \
                 (SELECT checkout_session.order_id FROM checkout_session \
                 WHERE checkout_session.session_id = $1 AND checkout_session.merchant_id = $3 \
                 AND checkout_session.amount = $4)) \
                 ON CONFLICT DO NOTHING",
            )
            .bind(request.request_id.as_str())
            .bind(request.payer.number())
            .bind(request.merchant.number())
            .bind(request.price.amount())
            .bind(fee_rate.basis_points())
            .bind(charge.fee)
            .bind(charge.payout)
            .bind(PaymentPublicId::generate()),
        )
        .await?;
        let payment = self
            .find_by_request_id(&request.request_id)
            .await?
            .ok_or_else(|| unreadable("request_id"))?;
        Ok(Claimed {
            payment,
            stored_by_this_claim,
        })
    }

    async fn conclude(&self, id: i64, outcome: PaymentStatus) -> Result<bool, StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payment SET payment_status = $2, close_requested_at = NULL, \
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
        before: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<Vec<Payment>, StoreFailed> {
        let (since, id) = before.unzip();
        self.payments(
            sqlx::query(select_where!(
                "request_membership_id = $1 \
                 AND ($2::timestamptz IS NULL OR (requested_at, payment_id) < ($2, $3)) \
                 ORDER BY requested_at DESC, payment_id DESC LIMIT $4"
            ))
            .bind(membership_id.number())
            .bind(since)
            .bind(id)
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

    async fn reviews_after(
        &self,
        attempts: i32,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<Vec<Swept>, StoreFailed> {
        let rows = self
            .rows(
                sqlx::query(concat!(
                    "SELECT ",
                    columns!(),
                    ", ",
                    close_unfinished!(),
                    " AS close_unfinished FROM payment \
                     WHERE payment_status = 'REQUESTED' AND sweep_attempts >= $1 \
                     AND ($2::timestamptz IS NULL OR (requested_at, payment_id) > ($2, $3)) \
                     ORDER BY requested_at, payment_id LIMIT $4"
                ))
                .bind(attempts)
                .bind(after.map(|(since, _)| since))
                .bind(after.map(|(_, id)| id))
                .bind(limit),
            )
            .await?;
        swept(&rows)
    }

    async fn reviews_count(&self, attempts: i32) -> Result<i64, StoreFailed> {
        sqlx::query_scalar(
            "SELECT count(*) FROM payment WHERE payment_status = 'REQUESTED' AND sweep_attempts >= $1",
        )
        .bind(attempts)
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)
    }

    async fn note_retry(
        &self,
        id: i64,
        attempts: i32,
        reason: &Reason,
    ) -> Result<Option<Payment>, StoreFailed> {
        self.note_review(id, attempts, reason, "RETRY", None).await
    }

    async fn note_close(
        &self,
        id: i64,
        attempts: i32,
        reason: &Reason,
    ) -> Result<Option<Payment>, StoreFailed> {
        self.note_review(id, attempts, reason, "CLOSE", Some("STARTED"))
            .await
    }

    async fn close_rules_disagree(&self) -> Result<i64, StoreFailed> {
        sqlx::query_scalar(concat!(
            "SELECT count(*) FROM payment WHERE payment_status = 'REQUESTED' AND ",
            close_unfinished!(),
            " <> (close_requested_at IS NOT NULL)"
        ))
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)
    }

    async fn close_unfinished(&self, id: i64) -> Result<bool, StoreFailed> {
        sqlx::query_scalar(concat!(
            "SELECT ",
            close_unfinished!(),
            " FROM payment WHERE payment_id = $1"
        ))
        .bind(id)
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)
    }

    async fn close_review(
        &self,
        payment: &Payment,
        debit: DebitVoiding,
        reason: &Reason,
    ) -> Result<bool, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let moved = match debit.concludes() {
            Some(outcome) => {
                sqlx::query(
                    "UPDATE payment SET payment_status = $2, close_requested_at = NULL, \
                     approved_at = CASE WHEN $2 = 'PAID' THEN now() END \
                     WHERE payment_id = $1 AND payment_status = 'REQUESTED'",
                )
                .bind(payment.id)
                .bind(outcome.as_str())
                .execute(&mut *transaction)
                .await
                .map_err(failed)?
                .rows_affected()
                    == 1
            }
            None => false,
        };
        sqlx::query(
            "INSERT INTO review_action \
             (payment_id, action, status_before, reason_code, reason, reference, staff, outcome, \
              voided_request_id) \
             VALUES ($1, 'CLOSE', 'REQUESTED', $2, $3, $4, $5, $6, $7)",
        )
        .bind(payment.id)
        .bind(reason.code.as_str())
        .bind(&reason.note)
        .bind(&reason.reference)
        .bind(&reason.staff)
        .bind(debit.recorded_as())
        .bind(debit.voided(payment))
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(moved)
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
                    columns!(),
                    ", ",
                    close_unfinished!(),
                    " AS close_unfinished"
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
                close_unfinished: row.try_get("close_unfinished").map_err(failed)?,
            })
        })
        .transpose()
    }

    async fn payable(&self) -> Result<Vec<Payment>, StoreFailed> {
        self.payments(sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM payment WHERE ",
            payable_where!(),
            " ORDER BY payment_id"
        )))
        .await
    }

    async fn payable_after(
        &self,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<Vec<Payment>, StoreFailed> {
        self.payments(
            sqlx::query(concat!(
                "SELECT ",
                columns!(),
                " FROM payment WHERE ",
                payable_where!(),
                " AND ($1::timestamptz IS NULL OR (requested_at, payment_id) > ($1, $2)) \
                 ORDER BY requested_at, payment_id LIMIT $3"
            ))
            .bind(after.map(|(since, _)| since))
            .bind(after.map(|(_, id)| id))
            .bind(limit),
        )
        .await
    }

    async fn payable_count(&self) -> Result<i64, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_scalar(concat!(
            "SELECT count(*) FROM payment WHERE ",
            payable_where!()
        ))
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)
    }

    async fn settle(&self, id: i64) -> Result<bool, StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payment SET payment_status = 'SETTLED', settled_at = now() \
                 WHERE payment_id = $1 AND payment_status = 'PAID' \
                   AND ((payout_owed = payout_offset AND payout_posted_at IS NOT NULL) \
                        OR EXISTS (SELECT 1 FROM payout_payment \
                                   JOIN payout ON payout.payout_id = payout_payment.payout_id \
                                   WHERE payout_payment.payment_id = $1 \
                                     AND payout.payout_status = ANY($2)))",
            )
            .bind(id)
            .bind(
                PayoutStatus::ALL
                    .into_iter()
                    .filter(|status| status.moved_money())
                    .map(PayoutStatus::as_str)
                    .collect::<Vec<_>>(),
            ),
        )
        .await
    }

    async fn payout_posted(&self, id: i64, quote: i64) -> Result<bool, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_scalar(
            "UPDATE payment SET payout_posted_at = coalesce(payout_posted_at, now()) \
             WHERE payment_id = $1 AND payout_owed IS NOT NULL AND payout_quote = $2 \
             RETURNING payment_id",
        )
        .bind(id)
        .bind(quote)
        .fetch_optional(&mut *connection)
        .await
        .map(|posted: Option<i64>| posted.is_some())
        .map_err(failed)
    }

    async fn discard_quote(&self, id: i64, quote: i64) -> Result<QuoteDiscard, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let held: Option<Option<i64>> = sqlx::query_scalar(
            "SELECT CASE WHEN payout_owed IS NOT NULL THEN payout_quote END FROM payment \
             WHERE payment_id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        if held.flatten() != Some(quote) {
            return Ok(QuoteDiscard::Replaced);
        }
        let discarded =
            discard_the_quote(&mut transaction, id, QuoteDroppedFor::StaleAnswer).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(if discarded {
            QuoteDiscard::Discarded
        } else {
            QuoteDiscard::Kept
        })
    }

    async fn received(
        &self,
        filter: &ReceivedFilter,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ReceivedPayment>, StoreFailed> {
        self.rows(
            sqlx::query(concat!(
                "SELECT listed.*, payout.payout_status AS last_payout_status, ",
                bank_silent_since_close!(),
                " AS last_payout_bank_silent FROM (SELECT ",
                columns!(),
                ", settlement_hold, ",
                linked_to_a_batch!(
                    "(payout_batch.outcome IS NULL OR payout_batch.outcome = 'MOVED')"
                ),
                " AS prepared, ",
                linked_to_a_batch!("payout_batch.return_number IS NOT NULL"),
                " AND NOT ",
                linked_to_a_batch!(
                    "(payout_batch.outcome IS NULL OR (payout_batch.outcome = 'MOVED' \
                      AND payout_batch.return_number IS NULL))"
                ),
                " AS payout_returned, ",
                merchant_is_paid!("payment.franchise_id"),
                " AS merchant_is_paid, ",
                merchant_mismatched!("payment.franchise_id"),
                " AS merchant_held, ",
                merchant_stop_named!("payment.franchise_id"),
                " AS merchant_stopped, ",
                refund_open!(),
                " AS refund_open, ",
                balance_negative_of_the_merchant!("$1"),
                " AS balance_negative, \
                 (SELECT payout_payment.payout_id FROM payout_payment \
                  WHERE payout_payment.payment_id = payment.payment_id \
                  ORDER BY payout_payment.attempt DESC LIMIT 1) AS last_payout_id \
                 FROM payment WHERE franchise_id = $1 \
                   AND ($2::timestamptz IS NULL OR requested_at >= $2) \
                   AND ($3::timestamptz IS NULL OR requested_at < $3) \
                   AND ($4::text IS NULL OR payment_status = $4) \
                   AND ($5::text IS NULL OR order_id = $5) \
                   AND ($6::uuid IS NULL OR public_id = $6) \
                   AND ($7::bigint IS NULL OR payment_id < $7) \
                 ORDER BY payment_id DESC LIMIT $8) listed \
                 LEFT JOIN payout ON payout.payout_id = listed.last_payout_id \
                 ORDER BY listed.payment_id DESC"
            ))
            .bind(filter.merchant.number())
            .bind(filter.period.from)
            .bind(filter.period.to)
            .bind(filter.status.map(PaymentStatus::as_str))
            .bind(filter.order_id.as_ref().map(OrderId::as_str))
            .bind(filter.public_id)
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
                sqlx::query(concat!(
                    "SELECT ",
                    sales_figures!(),
                    sales_of_the_merchant!()
                ))
                .bind(merchant.number())
                .bind(period.from)
                .bind(period.to),
            )
            .await?
            .ok_or_else(|| unreadable("count"))?;
        sales_of(&row)
    }

    async fn sales_by(
        &self,
        merchant: &MembershipId,
        period: Period,
        unit: StatisticsUnit,
        zone: &TimeZoneName,
    ) -> Result<Option<Vec<Bucket>>, StoreFailed> {
        let known = self
            .row(
                sqlx::query("SELECT 1 AS known FROM pg_timezone_names WHERE name = $1 LIMIT 1")
                    .bind(zone.as_str()),
            )
            .await?
            .is_some();
        if !known {
            return Ok(None);
        }
        self.rows(
            sqlx::query(concat!(
                "SELECT date_trunc($4, requested_at, $5) AS bucket, ",
                sales_figures!(),
                sales_of_the_merchant!(),
                " GROUP BY 1 ORDER BY 1"
            ))
            .bind(merchant.number())
            .bind(period.from)
            .bind(period.to)
            .bind(unit.field())
            .bind(zone.as_str()),
        )
        .await?
        .iter()
        .map(|row| {
            Ok(Bucket {
                start: row.try_get("bucket").map_err(failed)?,
                sales: sales_of(row)?,
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
    }
}

impl Merchants for PgStore {
    async fn admit(
        &self,
        request: &AdmissionRequest,
        account_registration: i64,
        fee_rate: FeeRate,
        designates_its_payout_account: bool,
    ) -> Result<Admitted, StoreFailed> {
        let enrolled = Merchant {
            id: request.merchant.clone(),
            fee_rate,
            status: MerchantStatus::Active,
        };
        let columns = columns_of(enrolled.changes_from(None));
        let mut transaction = self.database.begin().await.map_err(failed)?;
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
        .bind(request.merchant.number())
        .bind(fee_rate.basis_points())
        .bind(MerchantStatus::Active.as_str())
        .bind(&columns.terms)
        .bind(&columns.after)
        .bind(ENROLLED)
        .bind(ENROLLED_REASON)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let stored = sqlx::query(
            "INSERT INTO merchant_admission \
                 (merchant_id, business_number, representative_name, account_registration, \
                  terms_accepted_at, admitted_by) \
             VALUES ($1, $2, $3, $4, now(), $5) \
             ON CONFLICT (merchant_id) DO NOTHING",
        )
        .bind(request.merchant.number())
        .bind(request.business_number.as_str())
        .bind(request.representative_name.as_str())
        .bind(account_registration)
        .bind(request.by.name())
        .execute(&mut *transaction)
        .await;
        let stored = match stored {
            Ok(stored) => stored.rows_affected() > 0,
            Err(sqlx::Error::Database(refused))
                if refused.constraint() == Some(BUSINESS_NUMBER_OF_ONE_MERCHANT) =>
            {
                return Ok(Admitted::BusinessNumberTaken);
            }
            Err(failure) => return Err(failed(failure)),
        };
        if stored && designates_its_payout_account {
            sqlx::query(
                "INSERT INTO first_payout_account (merchant_id, account_registration, source) \
                 VALUES ($1, $2, 'ADMISSION')",
            )
            .bind(request.merchant.number())
            .bind(account_registration)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        }
        transaction.commit().await.map_err(failed)?;
        Ok(if stored {
            Admitted::Stored
        } else {
            Admitted::AdmittedBefore
        })
    }

    async fn merchant(&self, id: &MembershipId) -> Result<Option<Merchant>, StoreFailed> {
        self.row(
            sqlx::query(
                "SELECT merchant.merchant_id, merchant.fee_rate_basis_points, merchant.merchant_status \
                 FROM merchant JOIN merchant_admission USING (merchant_id) \
                 WHERE merchant.merchant_id = $1",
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
    ) -> Result<Option<Merchant>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(row) = sqlx::query(
            "SELECT merchant.merchant_id, merchant.fee_rate_basis_points, merchant.merchant_status \
             FROM merchant JOIN merchant_admission USING (merchant_id) \
             WHERE merchant.merchant_id = $1 FOR UPDATE OF merchant",
        )
        .bind(saved.id.number())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let changes = saved.changes_from(Some(&merchant(&row)?));
        if changes.is_empty() {
            return Ok(Some(saved.clone()));
        }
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
        Ok(Some(saved.clone()))
    }

    async fn standing(&self, id: &MembershipId) -> Result<Option<MerchantStanding>, StoreFailed> {
        let Some(row) = self
            .row(
                sqlx::query(concat!(
                    "SELECT merchant.merchant_id, merchant.fee_rate_basis_points, merchant.merchant_status, \
                     merchant_admission.business_number, merchant_admission.representative_name, \
                     merchant_admission.account_registration, merchant_admission.terms_accepted_at, \
                     merchant_admission.admitted_by, merchant_admission.admitted_at, \
                     noted.merchant_id IS NOT NULL AS payout_account_noted, \
                     noted.outcome AS payout_account_outcome, \
                     noted.last_answer AS payout_account_answer, \
                     refused.account_id AS new_account_needed_for, \
                     refused.since AS new_account_needed_since, \
                     suspension.* FROM merchant \
                     JOIN merchant_admission USING (merchant_id) \
                     LEFT JOIN first_payout_account noted USING (merchant_id) \
                     LEFT JOIN payout_batch_wait refused \
                       ON refused.merchant_id = merchant.merchant_id \
                         AND refused.reason = 'NEW_ACCOUNT_NEEDED' AND refused.account_id IS NOT NULL \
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
        let noted: bool = row.try_get("payout_account_noted").map_err(failed)?;
        let first_payout_account = if noted {
            let outcome: Option<String> = row.try_get("payout_account_outcome").map_err(failed)?;
            let answer: Option<String> = row.try_get("payout_account_answer").map_err(failed)?;
            Some(
                FirstPayoutAccount::noted(outcome.as_deref(), answer)
                    .ok_or_else(|| unreadable("outcome"))?,
            )
        } else {
            None
        };
        let refused_for: Option<i64> = row.try_get("new_account_needed_for").map_err(failed)?;
        let refused_since: Option<OffsetDateTime> =
            row.try_get("new_account_needed_since").map_err(failed)?;
        Ok(Some(MerchantStanding {
            new_payout_account_needed: refused_for.zip(refused_since).map(|(account, since)| {
                NewPayoutAccountNeeded {
                    account: PayoutAccountId(account),
                    since,
                }
            }),
            first_payout_account,
            merchant: merchant(&row)?,
            suspension: suspended.map(|_| recorded_change(&row)).transpose()?,
            admission: admission(&row)?,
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
    async fn return_walk_place(&self) -> Result<ReturnWalkPlace, StoreFailed> {
        let (revision, after, until, incarnation) = sqlx::query_as(
            "SELECT revision, walk_after, walk_until, ledger_incarnation FROM payout_return_walk",
        )
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)?;
        Ok(ReturnWalkPlace {
            revision,
            after,
            until,
            incarnation,
        })
    }

    async fn keep_the_returns_told(
        &self,
        read_at: &ReturnWalkPlace,
        told: &ReturnsTold,
    ) -> Result<bool, StoreFailed> {
        let (after, until) = told.place_to_go_on_from();
        let mut tx = self.database.begin().await.map_err(failed)?;
        let moved = sqlx::query(
            "UPDATE payout_return_walk SET revision = revision + 1, walk_after = $2, walk_until = $3, \
                 ledger_incarnation = $4, moved_at = now(), held_by = NULL, held_at = NULL \
             WHERE revision = $1",
        )
        .bind(read_at.revision)
        .bind(after)
        .bind(until)
        .bind(&told.incarnation)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        if moved.rows_affected() == 0 {
            return Ok(false);
        }
        sqlx::query(
            "UPDATE payout_batch SET return_told_at = now() \
             WHERE return_told_at IS NULL \
               AND batch_id IN (SELECT batch_id FROM payout_batch_payment WHERE payment_id = ANY($1))",
        )
        .bind(&told.of_payments)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(true)
    }

    async fn give_up_the_return_walk_place(
        &self,
        read_at: &ReturnWalkPlace,
        why: &str,
    ) -> Result<(), StoreFailed> {
        sqlx::query(
            "UPDATE payout_return_walk SET revision = revision + 1, walk_after = NULL, walk_until = NULL, \
                 ledger_incarnation = NULL, held_by = $2, held_at = now() \
             WHERE revision = $1",
        )
        .bind(read_at.revision)
        .bind(cut(why.to_owned()))
        .execute(self.database.pool())
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn hold_the_return_walk(
        &self,
        read_at: &ReturnWalkPlace,
        why: &str,
    ) -> Result<(), StoreFailed> {
        sqlx::query(
            "UPDATE payout_return_walk SET held_by = $2, held_at = now() WHERE revision = $1",
        )
        .bind(read_at.revision)
        .bind(cut(why.to_owned()))
        .execute(self.database.pool())
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn return_walk_is_held(&self) -> Result<bool, StoreFailed> {
        sqlx::query_scalar("SELECT held_by IS NOT NULL FROM payout_return_walk")
            .fetch_one(self.database.pool())
            .await
            .map_err(failed)
    }

    async fn attempt(
        &self,
        attempt: &PayoutAttempt,
        merchant: &MembershipId,
        amount: i64,
    ) -> Result<Option<(PayoutAttempt, PayoutStatus, bool)>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SELECT 1 FROM payment WHERE payment_id = $1 FOR UPDATE")
            .bind(attempt.payment_id)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let claimed = sqlx::query(concat!(
                "WITH previous AS ( \
                     SELECT payout_payment.attempt, payout.payout_status, ",
                bank_silent_since_close!(),
                " AS bank_silent_since_close \
                     FROM payout_payment JOIN payout ON payout.payout_id = payout_payment.payout_id \
                     WHERE payout_payment.payment_id = $6 \
                     ORDER BY payout_payment.attempt DESC LIMIT 1), \
                 claimed AS ( \
                     INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, requested_at, public_id) \
                     SELECT $1, $2, $3, $4, $5, 'UNCONFIRMED', now(), $9 \
                     WHERE coalesce((SELECT attempt FROM previous), 0) = $7 - 1 \
                       AND EXISTS (SELECT 1 FROM payment posted WHERE posted.payment_id = $6 \
                                   AND posted.payout_owed IS NOT NULL AND posted.payout_posted_at IS NOT NULL) \
                       AND coalesce((SELECT payout_status = ANY($8) AND NOT bank_silent_since_close FROM previous), true) \
                       AND NOT EXISTS (SELECT 1 FROM old_payout_handover asked WHERE asked.payment_id = $6) \
                       AND NOT EXISTS (SELECT 1 FROM payout_preparation of_the_batches \
                                       WHERE of_the_batches.payment_id = $6 \
                                         AND of_the_batches.batch_source IS NOT NULL) \
                       AND NOT EXISTS (SELECT 1 FROM payout_payment earlier \
                                       JOIN payout closed ON closed.payout_id = earlier.payout_id \
                                       WHERE earlier.payment_id = $6 AND closed.payout_status = 'CLOSED_BUT_PAID') \
                     ON CONFLICT (request_id) DO NOTHING \
                     RETURNING payout_id) \
                 INSERT INTO payout_payment (payout_id, payment_id, attempt) \
                 SELECT payout_id, $6, $7 FROM claimed"
            ))
            .bind(attempt.request_id())
            .bind(merchant.number())
            .bind(amount)
            .bind(&attempt.account.bank_name)
            .bind(&attempt.account.account_number)
            .bind(attempt.payment_id)
            .bind(attempt.attempt)
            .bind(statuses(&PayoutStatus::BEFORE_A_NEW_ATTEMPT))
            .bind(PayoutPublicId::generate())
            .execute(&mut *transaction)
            .await
            .map_err(failed)?
            .rows_affected()
            > 0;
        transaction.commit().await.map_err(failed)?;
        Ok(self
            .last_attempt(attempt.payment_id)
            .await?
            .map(|(last, payout)| (last, payout.status, claimed)))
    }

    async fn last_attempt(
        &self,
        payment_id: i64,
    ) -> Result<Option<(PayoutAttempt, LastPayout)>, StoreFailed> {
        self.row(sqlx::query(last_attempt_of_payment!()).bind(payment_id))
            .await?
            .as_ref()
            .map(|row| {
                let (attempt, status) = attempt_of(payment_id, row)?;
                Ok((
                    attempt,
                    LastPayout {
                        status,
                        bank_silent_since_close: row
                            .try_get("bank_silent_since_close")
                            .map_err(failed)?,
                    },
                ))
            })
            .transpose()
    }

    async fn payments_whose_payout_awaits_the_bank_or_the_ledger(
        &self,
    ) -> Result<Vec<i64>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_scalar(concat!(
            "SELECT payout_payment.payment_id \
             FROM payout JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
             JOIN payment ON payment.payment_id = payout_payment.payment_id \
             WHERE (payout.payout_status = ANY($1) OR payout.payout_status = ANY($2)) AND ",
            the_last_attempt_of_a_paid_payment!(),
            " ORDER BY payout.payout_status = ANY($2), payout.unanswered_since IS NOT NULL, random()"
        ))
        .bind(statuses(&PayoutStatus::OPEN))
        .bind(
            PayoutStatus::ALL
                .into_iter()
                .filter(|status| status.moved_money())
                .map(PayoutStatus::as_str)
                .collect::<Vec<_>>(),
        )
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)
    }

    async fn answered(
        &self,
        attempt: &PayoutAttempt,
        answer: &BankAnswer,
        review_after: Duration,
    ) -> Result<(PayoutStatus, bool), StoreFailed> {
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
            (None, _) => sqlx::query(
                "SELECT payout_status, false AS changed FROM payout WHERE request_id = $1",
            )
            .bind(attempt.request_id()),
        };
        let row = self.row(query).await?.ok_or_else(|| unreadable("payout"))?;
        let status =
            payout_status(&row, "payout_status")?.ok_or_else(|| unreadable("payout_status"))?;
        Ok((status, row.try_get("changed").map_err(failed)?))
    }

    async fn hold_the_quote(
        &self,
        payment_id: i64,
        quote: i64,
        hold: SettlementHold,
    ) -> Result<bool, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query(
            "UPDATE payment SET settlement_hold = $3, settlement_held_at = now() \
             WHERE payment_id = $1 AND payment_status = 'PAID' \
               AND payout_owed IS NOT NULL AND payout_quote = $2",
        )
        .bind(payment_id)
        .bind(quote)
        .bind(hold.as_str())
        .execute(&mut *connection)
        .await
        .map(|done| done.rows_affected() == 1)
        .map_err(failed)
    }

    async fn release(&self, payment_id: i64) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payment SET settlement_hold = NULL, settlement_held_at = NULL \
                 WHERE payment_id = $1 AND settlement_hold IS NOT NULL",
            )
            .bind(payment_id),
        )
        .await?;
        Ok(())
    }

    async fn unpaid(&self) -> Result<Vec<UnpaidPayment>, StoreFailed> {
        let unpaid = self.unpaid_rows(None, None).await?;
        self.unpaid.report(unpaid_by_reason(
            &unpaid,
            &self.payouts_due,
            OffsetDateTime::now_utc(),
        ));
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

    async fn payouts(
        &self,
        status: PayoutStatus,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<Payout>, StoreFailed> {
        self.rows(
            sqlx::query(select_payouts_where!(
                "payout.payout_status = $1 AND ($2::bigint IS NULL OR payout.payout_id < $2) \
                 ORDER BY payout.payout_id DESC LIMIT $3"
            ))
            .bind(status.as_str())
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(payout)
        .collect()
    }

    async fn batch_payouts(
        &self,
        status: PayoutStatus,
        before: Option<uuid::Uuid>,
        limit: i64,
    ) -> Result<Vec<BatchPayout>, StoreFailed> {
        let query = match BatchPayout::outcome_under(status) {
            None => return Ok(Vec::new()),
            Some(BatchOutcome::OPEN) => sqlx::query(select_batch_payouts_where!(
                "outcome IS NULL AND ($2::uuid IS NULL OR batch_id < $2) \
                 ORDER BY batch_id DESC LIMIT $3"
            ))
            .bind(BatchPayout::PAYMENTS_NAMED)
            .bind(before)
            .bind(limit),
            Some(outcome) => sqlx::query(select_batch_payouts_where!(
                "outcome = $4 AND ($2::uuid IS NULL OR batch_id < $2) \
                 ORDER BY batch_id DESC LIMIT $3"
            ))
            .bind(BatchPayout::PAYMENTS_NAMED)
            .bind(before)
            .bind(limit)
            .bind(outcome),
        };
        self.rows(query).await?.iter().map(batch_payout).collect()
    }

    async fn batch_payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        before: Option<uuid::Uuid>,
        limit: i64,
    ) -> Result<Vec<BatchPayout>, StoreFailed> {
        self.rows(
            sqlx::query(select_batch_payouts_where!(
                "merchant_id = $2 AND (outcome IS NULL OR outcome IN ('MOVED', 'REFUSED')) \
                 AND ($3::timestamptz IS NULL OR made_at >= $3) \
                 AND ($4::timestamptz IS NULL OR made_at < $4) \
                 AND ($5::uuid IS NULL OR batch_id < $5) \
                 ORDER BY batch_id DESC LIMIT $6"
            ))
            .bind(BatchPayout::PAYMENTS_NAMED)
            .bind(merchant.number())
            .bind(period.from)
            .bind(period.to)
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(batch_payout)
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
            sqlx::query(concat!(
                "SELECT payout_id, public_id, request_id, amount, bank_name, bank_account_number, payout_status, \
                 refusal_code, requested_at, answered_at, ",
                bank_silent_since_close!(),
                " AS bank_silent_since_close, \
                 ARRAY(SELECT payout_payment.payment_id FROM payout_payment \
                       WHERE payout_payment.payout_id = payout.payout_id \
                       ORDER BY payout_payment.payment_id, payout_payment.attempt) AS payment_ids, \
                 ARRAY(SELECT payment.public_id FROM payout_payment \
                       JOIN payment ON payment.payment_id = payout_payment.payment_id \
                       WHERE payout_payment.payout_id = payout.payout_id \
                       ORDER BY payout_payment.payment_id, payout_payment.attempt) AS payment_public_ids, \
                 ARRAY(SELECT payout_payment.attempt FROM payout_payment \
                       WHERE payout_payment.payout_id = payout.payout_id \
                       ORDER BY payout_payment.payment_id, payout_payment.attempt) AS attempts \
                 FROM payout WHERE merchant_id = $1 \
                   AND ($2::timestamptz IS NULL OR requested_at >= $2) \
                   AND ($3::timestamptz IS NULL OR requested_at < $3) \
                   AND ($4::bigint IS NULL OR payout_id < $4) \
                 ORDER BY payout_id DESC LIMIT $5"
            ))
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
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(waiting) = sqlx::query(concat!(
            "SELECT payout_payment.payment_id, payout_payment.attempt, payout.bank_name, \
             payout.bank_account_number, payout.payout_status \
             FROM payout JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
             WHERE payout.payout_id = $1 AND payout.payout_status = ANY($2) AND ",
            the_last_attempt_of_a_paid_payment!(),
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
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(refused) = sqlx::query(concat!(
            "SELECT payout_payment.payment_id, payout_payment.attempt, payout.bank_name, \
             payout.bank_account_number, payout.payout_status, payout.merchant_id, payout.amount \
             FROM payout JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
             WHERE payout.payout_id = $1 AND payout.payout_status = 'REFUSED' \
               AND NOT EXISTS (SELECT 1 FROM payout_payment earlier \
                               JOIN payout closed ON closed.payout_id = earlier.payout_id \
                               WHERE earlier.payment_id = payout_payment.payment_id \
                                 AND closed.payout_status = 'CLOSED_BUT_PAID') AND ",
            the_last_attempt_of_a_paid_payment_of_a_merchant_that_is_paid!(),
            " AND NOT ",
            merchant_mismatched!("payout.merchant_id"),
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
        sqlx::query("SELECT 1 FROM payment WHERE payment_id = $1 FOR UPDATE")
            .bind(payment_id)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let handover_asked: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM old_payout_handover asked WHERE asked.payment_id = $1)",
        )
        .bind(payment_id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        if handover_asked {
            return Ok(None);
        }
        let (previous, _) = attempt_of(payment_id, &refused)?;
        let next = PayoutAttempt {
            attempt: previous.attempt + 1,
            ..previous
        };
        let Some(new_payout) = sqlx::query_scalar::<_, i64>(
            "INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, requested_at, public_id) \
             VALUES ($1, $2, $3, $4, $5, 'UNCONFIRMED', now(), $6) \
             ON CONFLICT (request_id) DO NOTHING RETURNING payout_id",
        )
        .bind(next.request_id())
        .bind(refused.try_get::<i64, _>("merchant_id").map_err(failed)?)
        .bind(refused.try_get::<i64, _>("amount").map_err(failed)?)
        .bind(&next.account.bank_name)
        .bind(&next.account.account_number)
        .bind(PayoutPublicId::generate())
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
        approval: Option<i64>,
    ) -> Result<Option<Payment>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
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
            Some(Closed { outcome, approval }),
        )
        .await?;
        if let Some(approval) = approval {
            carried_out_in(&mut transaction, approval, closed_as.as_str())
                .await
                .map_err(failed)?;
        }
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

    async fn paid_twice(&self, payout_id: Option<i64>) -> Result<Vec<PaidTwice>, StoreFailed> {
        self.rows(
            sqlx::query(
                "SELECT payout.payout_id, payout.request_id, payout_payment.payment_id, \
                        payout.merchant_id, payout.amount \
                 FROM payout JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
                 WHERE payout.payout_status = 'CLOSED_BUT_PAID' \
                   AND CASE WHEN $1::bigint IS NULL THEN payout.claim_booked_at IS NULL \
                            ELSE payout.payout_id = $1 AND payout.acknowledged_at IS NULL END \
                   AND EXISTS (SELECT 1 FROM payout_payment other \
                               JOIN payout landed ON landed.payout_id = other.payout_id \
                               WHERE other.payment_id = payout_payment.payment_id \
                                 AND landed.payout_id <> payout.payout_id \
                                 AND (landed.payout_status = ANY($2) \
                                      OR (landed.payout_status = 'CLOSED_BUT_PAID' \
                                          AND landed.payout_id < payout.payout_id))) \
                 ORDER BY payout.payout_id",
            )
            .bind(payout_id)
            .bind(&MOVED_MONEY[..]),
        )
        .await?
        .iter()
        .map(|row| {
            Ok(PaidTwice {
                payout_id: row.try_get("payout_id").map_err(failed)?,
                request_id: row.try_get("request_id").map_err(failed)?,
                payment_id: row.try_get("payment_id").map_err(failed)?,
                merchant_id: row.try_get("merchant_id").map_err(failed)?,
                amount: row.try_get("amount").map_err(failed)?,
            })
        })
        .collect()
    }

    async fn claim_booked(&self, payout_id: i64) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payout SET claim_booked_at = now() WHERE payout_id = $1 AND claim_booked_at IS NULL",
            )
            .bind(payout_id),
        )
        .await
        .map(|_| ())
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
            .map(SettlementHold::as_str)
            .collect();
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(held) = sqlx::query_scalar::<_, String>(concat!(
            "SELECT settlement_hold FROM payment \
             WHERE payment_id = $1 AND payment_status = 'PAID' AND settlement_hold = ANY($2) \
               AND ",
            merchant_is_paid!("payment.franchise_id"),
            " AND NOT ",
            merchant_mismatched!("payment.franchise_id"),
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
            given_up: row.try_get("given_up")?,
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
const MOVED_MONEY: [&str; 3] = ["PAID", "PAID_DESPITE_REFUSAL", "CLOSED_AS_PAID"];

impl MerchantReconciliations for PgStore {
    async fn payment_books(&self, given_up_after: i32) -> Result<PaymentBooks, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let (up_to, read_at, writes_seen): (i64, OffsetDateTime, i64) = sqlx::query_as(
            "SELECT coalesce(max(payment_id), 0), statement_timestamp(), \
                    coalesce((SELECT writes FROM merchant_reconciliation_run), 0) \
             FROM payment",
        )
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let rows = sqlx::query(
            "SELECT franchise_id, \
                    coalesce(sum(request_price) FILTER (WHERE paid), 0)::bigint AS sales, \
                    coalesce(sum(refunded_amount) FILTER (WHERE paid), 0)::bigint AS refunds, \
                    coalesce(sum(fee - refunded_fee) FILTER (WHERE paid), 0)::bigint AS fees, \
                    coalesce(sum(sent) FILTER (WHERE payment_status = 'SETTLED'), 0)::bigint AS paid_out, \
                    coalesce(sum(sent) FILTER (WHERE payment_status = 'PAID'), 0)::bigint AS not_paid_out, \
                    coalesce(sum(sent) FILTER (WHERE payment_status = 'SETTLED' AND returned), 0)::bigint AS returned_payouts, \
                    coalesce(sum(sent) FILTER (WHERE payment_status = 'SETTLED' AND returned AND leaving_again), 0)::bigint AS returned_payouts_leaving_again, \
                    coalesce(sum(sent) FILTER (WHERE payment_status = 'PAID' AND tried), 0)::bigint AS tried_payouts, \
                    coalesce(sum(shares_in_flight), 0)::bigint AS shares_in_flight, \
                    coalesce(sum(shares_unrecorded), 0)::bigint AS shares_unrecorded, \
                    coalesce(sum(fees_back_in_flight), 0)::bigint AS fees_back_in_flight, \
                    coalesce(sum(fees_back_unrecorded), 0)::bigint AS fees_back_unrecorded, \
                    coalesce(sum(refund_entries), 0)::bigint AS refund_entries, \
                    coalesce(sum(refund_entries_in_flight), 0)::bigint AS refund_entries_in_flight, \
                    coalesce(sum(coalesce(after_shares, 0) - kept) FILTER (WHERE paid), 0)::bigint AS receivable, \
                    coalesce(sum(coalesce(after_shares_recorded, 0) - kept) FILTER (WHERE paid), 0)::bigint AS receivable_recorded, \
                    coalesce(sum(after_shares_in_flight) FILTER (WHERE paid), 0)::bigint AS after_shares_in_flight, \
                    coalesce(sum(after_shares_undecided) FILTER (WHERE payment_status = 'PAID' AND NOT posted AND NOT tried), 0)::bigint AS after_shares_undecided, \
                    coalesce(sum(kept) FILTER (WHERE payment_status = 'PAID' AND NOT tried), 0)::bigint AS offsets_in_flight, \
                    coalesce(sum(payout) FILTER (WHERE payment_status = 'REQUESTED' AND NOT given_up), 0)::bigint AS requested_payouts, \
                    coalesce(sum(fee) FILTER (WHERE payment_status = 'REQUESTED' AND NOT given_up), 0)::bigint AS requested_fees, \
                    coalesce(sum(payout) FILTER (WHERE payment_status = 'REQUESTED' AND given_up), 0)::bigint AS given_up_payouts, \
                    coalesce(sum(fee) FILTER (WHERE payment_status = 'REQUESTED' AND given_up), 0)::bigint AS given_up_fees, \
                    count(*) FILTER (WHERE (payment_status = 'SETTLED' AND paid_payouts \
                                              - CASE WHEN paid_payouts > 1 THEN acknowledged_closed_but_paid ELSE 0 END \
                                              <> CASE WHEN sent > 0 THEN 1 ELSE 0 END) \
                                        OR (payment_status NOT IN ('PAID', 'SETTLED') AND paid_payouts > 0)) AS out_of_step \
             FROM (SELECT payment.franchise_id, payment.payment_status, payment.request_price, payment.fee, payment.payout, \
                          payment.refunded_amount, payment.refunded_fee, \
                          payment.payment_status IN ('PAID', 'SETTLED') AS paid, \
                          payment.sweep_attempts >= $2 AS given_up, \
                          coalesce(payment.payout_owed - payment.payout_offset, \
                                   payment.payout - payment.refunded_amount + payment.refunded_fee) AS sent, \
                          coalesce(payment.payout_offset, 0) AS kept, \
                          payment.payout_posted_at IS NOT NULL AS posted, \
                          refunds.shares_in_flight, refunds.shares_unrecorded, refunds.fees_back_in_flight, \
                          refunds.fees_back_unrecorded, refunds.refund_entries, refunds.refund_entries_in_flight, \
                          refunds.after_shares, refunds.after_shares_recorded, refunds.after_shares_in_flight, \
                          refunds.after_shares_undecided, \
                          coalesce(batches.returned, false) AS returned, \
                          coalesce(batches.leaving_again, false) AS leaving_again, \
                          (coalesce(batches.taken, false) OR EXISTS (SELECT 1 FROM payout_payment
                                  WHERE payout_payment.payment_id = payment.payment_id)) AS tried, \
                          (SELECT count(*) FROM payout_payment \
                           JOIN payout ON payout.payout_id = payout_payment.payout_id \
                           WHERE payout_payment.payment_id = payment.payment_id \
                             AND payout.payout_status = ANY($1)) + coalesce(batches.moved, 0) AS paid_payouts, \
                          (SELECT count(*) FROM payout_payment \
                           JOIN payout ON payout.payout_id = payout_payment.payout_id \
                           WHERE payout_payment.payment_id = payment.payment_id \
                             AND payout.payout_status = 'CLOSED_BUT_PAID' \
                             AND payout.acknowledged_at IS NOT NULL) AS acknowledged_closed_but_paid \
                   FROM payment LEFT JOIN ( \
                       SELECT linked.payment_id, bool_or(payout_batch.outcome IS NULL OR payout_batch.outcome = 'MOVED') AS taken, \
                              greatest(count(*) FILTER (WHERE payout_batch.outcome = 'MOVED' \
                                                          AND payout_batch.return_number IS NULL), \
                                       least(count(*) FILTER (WHERE payout_batch.outcome = 'MOVED'), 1)) AS moved, \
                              bool_or(payout_batch.return_number IS NOT NULL) \
                                AND NOT bool_or(payout_batch.outcome = 'MOVED' \
                                                AND payout_batch.return_number IS NULL) AS returned, \
                              bool_or(payout_batch.outcome IS NULL) AS leaving_again \
                       FROM payout_batch_payment linked JOIN payout_batch USING (batch_id) \
                       GROUP BY linked.payment_id) batches USING (payment_id) LEFT JOIN LATERAL ( \
                       SELECT sum(merchant_share) FILTER (WHERE refund_status = 'REQUESTED' AND NOT after_payout) AS shares_in_flight, \
                              sum(merchant_share) FILTER (WHERE refund_status IN ('AWAITING_APPROVAL', 'NO_WALLET_TO_RECEIVE') \
                                                            AND NOT after_payout) AS shares_unrecorded, \
                              sum(fee_back) FILTER (WHERE refund_status = 'REQUESTED') AS fees_back_in_flight, \
                              sum(fee_back) FILTER (WHERE refund_status IN ('AWAITING_APPROVAL', 'NO_WALLET_TO_RECEIVE')) AS fees_back_unrecorded, \
                              count(*) FILTER (WHERE refund_status = 'SUCCEEDED' AND merchant_share > 0) AS refund_entries, \
                              count(*) FILTER (WHERE refund_status = 'REQUESTED' AND merchant_share > 0) AS refund_entries_in_flight, \
                              sum(merchant_share) FILTER (WHERE refund_status <> 'REFUSED' AND after_payout) AS after_shares, \
                              sum(merchant_share) FILTER (WHERE refund_status = 'SUCCEEDED' AND after_payout) AS after_shares_recorded, \
                              sum(merchant_share) FILTER (WHERE refund_status = 'REQUESTED' AND after_payout) AS after_shares_in_flight, \
                              sum(merchant_share) FILTER (WHERE refund_status = 'REQUESTED' AND after_payout AND line_mode = 'LEDGER') AS after_shares_undecided \
                       FROM refund WHERE refund.payment_id = payment.payment_id) refunds ON true) counted \
             GROUP BY franchise_id",
        )
        .bind(
            PayoutStatus::ALL
                .into_iter()
                .filter(|status| status.moved_money())
                .map(PayoutStatus::as_str)
                .collect::<Vec<_>>(),
        )
        .bind(given_up_after)
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        let mut books = PaymentBooks {
            up_to,
            read_at: Some(read_at),
            writes_seen,
            ..PaymentBooks::default()
        };
        for row in rows {
            let whole = |column: &str| row.try_get::<i64, _>(column).map_err(failed);
            books.fees += whole("fees")?;
            books.requested_fees += whole("requested_fees")?;
            books.given_up_fees += whole("given_up_fees")?;
            books.fees_back_in_flight += whole("fees_back_in_flight")?;
            books.fees_back_unrecorded += whole("fees_back_unrecorded")?;
            books.merchants.insert(
                whole("franchise_id")?,
                MerchantPayments {
                    sales: whole("sales")?,
                    fees: whole("fees")?,
                    paid_out: whole("paid_out")?,
                    not_paid_out: whole("not_paid_out")?,
                    tried_payouts: whole("tried_payouts")?,
                    requested_payouts: whole("requested_payouts")?,
                    given_up_payouts: whole("given_up_payouts")?,
                    payouts_out_of_step: whole("out_of_step")?,
                    returned_payouts: whole("returned_payouts")?,
                    returned_payouts_leaving_again: whole("returned_payouts_leaving_again")?,
                    refunds: whole("refunds")?,
                    refunded_shares_in_flight: whole("shares_in_flight")?,
                    refunded_shares_unrecorded: whole("shares_unrecorded")?,
                    refund_entries: whole("refund_entries")?,
                    refund_entries_in_flight: whole("refund_entries_in_flight")?,
                    receivable: whole("receivable")?,
                    receivable_recorded: whole("receivable_recorded")?,
                    refunded_shares_after_payout_in_flight: whole("after_shares_in_flight")?,
                    refunded_shares_after_payout_undecided: whole("after_shares_undecided")?,
                    offsets_in_flight: whole("offsets_in_flight")?,
                },
            );
        }
        Ok(books)
    }

    async fn note_reconciliation(
        &self,
        books: &PaymentBooks,
        found: &[Mismatch],
    ) -> Result<bool, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(MERCHANT_RECONCILIATION_LOCK)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let superseded: bool = sqlx::query_scalar(
            "SELECT coalesce((SELECT writes FROM merchant_reconciliation_run), 0) <> $1",
        )
        .bind(books.writes_seen)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        if superseded {
            return Ok(false);
        }
        for mismatch in found {
            sqlx::query(
                "INSERT INTO merchant_reconciliation_mismatch \
                 (merchant_id, equation, expected, in_flight, found, given_up, first_seen_at, last_checked_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, now(), now()) \
                 ON CONFLICT (merchant_id, equation) WHERE resolved_at IS NULL DO UPDATE \
                 SET expected = EXCLUDED.expected, in_flight = EXCLUDED.in_flight, \
                     found = EXCLUDED.found, given_up = EXCLUDED.given_up, \
                     last_checked_at = EXCLUDED.last_checked_at",
            )
            .bind(mismatch.merchant)
            .bind(mismatch.equation.as_str())
            .bind(mismatch.expected)
            .bind(mismatch.in_flight)
            .bind(mismatch.found)
            .bind(mismatch.given_up)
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
            "INSERT INTO merchant_reconciliation_run (run, checked_at, up_to, snapshot_at, writes) \
             VALUES (true, now(), $1, $2, 1) \
             ON CONFLICT (run) DO UPDATE SET checked_at = EXCLUDED.checked_at, up_to = EXCLUDED.up_to, \
             snapshot_at = EXCLUDED.snapshot_at, writes = merchant_reconciliation_run.writes + 1",
        )
        .bind(books.up_to)
        .bind(books.read_at)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(true)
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
        let mismatches = self.open_mismatches(merchant, None).await?;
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
        outcome: &str,
        reason: &Reason,
    ) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "INSERT INTO review_action \
                 (merchant_id, action, status_before, outcome, reason_code, reason, reference, staff) \
                 VALUES ($1, 'RECONCILE_AGAIN', $2, $3, $4, $5, $6, $7)",
            )
            .bind(merchant.number())
            .bind(state_before)
            .bind(outcome)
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
        let mut transaction = self.database.begin().await.map_err(failed)?;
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

    async fn schedule_changes(
        &self,
        before: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<Vec<ScheduleChange>, StoreFailed> {
        let (since, id) = before.unzip();
        self.rows(
            sqlx::query(
                "SELECT change_id, every_seconds_before, every_seconds_after, reason_code, reason, \
                 reference, staff, changed_at FROM merchant_reconciliation_schedule_change \
                 WHERE $1::timestamptz IS NULL OR (changed_at, change_id) < ($1, $2) \
                 ORDER BY changed_at DESC, change_id DESC LIMIT $3",
            )
            .bind(since)
            .bind(id)
            .bind(limit),
        )
        .await?
        .iter()
        .map(|row| {
            Ok(ScheduleChange {
                change_id: row.try_get("change_id")?,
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

impl Refunds for PgStore {
    async fn ask_refund(
        &self,
        asked: &AskedRefund,
        merchant: Option<&MembershipId>,
        policy: RefundPolicy,
    ) -> Result<RefundAsked, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(row) = sqlx::query(concat!(
            select_where!("payment_id = $1 AND ($2::bigint IS NULL OR franchise_id = $2)"),
            " FOR UPDATE"
        ))
        .bind(asked.payment_id)
        .bind(merchant.map(MembershipId::number))
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(RefundAsked::PaymentNotFound);
        };
        let paid = payment(&row)?;
        let earlier = sqlx::query(select_refunds_where!(
            "merchant_id = $1 AND idempotency_key = $2"
        ))
        .bind(paid.request.merchant.number())
        .bind(&asked.idempotency_key)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        if let Some(earlier) = earlier {
            let earlier = refund(&earlier)?;
            return Ok(if asked.same_request_as(&earlier) {
                RefundAsked::Repeated(earlier)
            } else {
                RefundAsked::KeyReused
            });
        }
        sqlx::query(
            "UPDATE payment SET payout_owed = payout - refunded_amount + refunded_fee, payout_offset = 0, \
                                payout_fee = fee - refunded_fee, payout_quote = payout_quote + 1 \
             WHERE payment_id = $1 AND payout_owed IS NULL \
               AND (payout_started_at IS NOT NULL OR payment_status = 'SETTLED' \
                    OR EXISTS (SELECT 1 FROM payout_payment WHERE payout_payment.payment_id = payment.payment_id))",
        )
        .bind(paid.id)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let after_payout: bool =
            sqlx::query_scalar("SELECT payout_owed IS NOT NULL FROM payment WHERE payment_id = $1")
                .bind(paid.id)
                .fetch_one(&mut *transaction)
                .await
                .map_err(failed)?;
        let merchant_number = paid.request.merchant.number();
        let controls = controls_of(&mut transaction, merchant_number).await?;
        if controls.daily_amount_limit.is_some() || controls.daily_count_limit.is_some() {
            sqlx::query(
                "SELECT pg_advisory_xact_lock(hashtextextended('merchant-refund-limit:' || $1, 0))",
            )
            .bind(merchant_number.to_string())
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        }
        let decided = asked.decide(&paid, policy, controls, OffsetDateTime::now_utc());
        let mut approval_reason = None;
        let (split, status, refusal) = match decided {
            Ok(split) => {
                approval_reason = controls.approval_needed(
                    used_in_a_day(&mut transaction, merchant_number).await?,
                    split.amount,
                );
                let status = if approval_reason.is_some() {
                    RefundStatus::AwaitingApproval
                } else {
                    RefundStatus::Requested
                };
                (split, status, None)
            }
            Err(refusal) => {
                let amount = asked.amount.unwrap_or(paid.refundable()).max(0);
                (
                    RefundSplit {
                        amount,
                        fee_back: 0,
                        merchant_share: amount,
                    },
                    RefundStatus::Refused,
                    Some(refusal),
                )
            }
        };
        let inserted = sqlx::query(concat!(
            "INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, asked_amount, \
             expected_refundable_amount, amount, fee_back, merchant_share, reason, memo, requester_kind, \
             requester, refund_status, refusal_reason, requested_at, concluded_at, last_tried_at, after_payout, \
             reference, approval_reason, public_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, now(), \
             CASE WHEN $14 = 'REFUSED' THEN now() END, now(), $16, $17, $18, $19) \
             ON CONFLICT (merchant_id, idempotency_key) DO NOTHING RETURNING ",
            refund_columns!()
        ))
        .bind(paid.id)
        .bind(paid.request.merchant.number())
        .bind(paid.request.payer.number())
        .bind(&asked.idempotency_key)
        .bind(asked.amount)
        .bind(asked.expected_refundable)
        .bind(split.amount)
        .bind(split.fee_back)
        .bind(split.merchant_share)
        .bind(asked.reason.as_str())
        .bind(&asked.memo)
        .bind(asked.requester.kind())
        .bind(asked.requester.name())
        .bind(status.as_str())
        .bind(refusal.map(RefundRefusal::as_str))
        .bind(after_payout)
        .bind(&asked.reference)
        .bind(approval_reason.map(ApprovalReason::as_str))
        .bind(RefundPublicId::generate())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        let Some(inserted) = inserted else {
            transaction.rollback().await.map_err(failed)?;
            let earlier = self
                .row(
                    sqlx::query(select_refunds_where!(
                        "merchant_id = $1 AND idempotency_key = $2"
                    ))
                    .bind(paid.request.merchant.number())
                    .bind(&asked.idempotency_key),
                )
                .await?
                .ok_or_else(|| unreadable("idempotency_key"))?;
            let earlier = refund(&earlier)?;
            return Ok(if asked.same_request_as(&earlier) {
                RefundAsked::Repeated(earlier)
            } else {
                RefundAsked::KeyReused
            });
        };
        let taken = refund(&inserted)?;
        if status != RefundStatus::Refused {
            sqlx::query(
                "UPDATE payment SET refunded_amount = refunded_amount + $2, \
                 refunded_fee = refunded_fee + $3, refund_count = refund_count + 1 \
                 WHERE payment_id = $1",
            )
            .bind(paid.id)
            .bind(split.amount)
            .bind(split.fee_back)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        }
        webhooks::publish_refund_event(&mut transaction, None, &taken).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(if status != RefundStatus::Refused {
            RefundAsked::Taken(taken)
        } else {
            RefundAsked::Refused(taken)
        })
    }

    async fn begin_refund_attempt(&self, id: i64) -> Result<RefundAttempt, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(held) = lock_payment_of_refund(&mut transaction, id).await? else {
            return Err(unreadable("refund_id"));
        };
        if held.status != RefundStatus::Requested {
            return Ok(RefundAttempt::NotRequested(Box::new(held)));
        }
        if sent_before_the_turn(&mut transaction, id).await? {
            return Ok(RefundAttempt::SentBeforeTheTurn(Box::new(held)));
        }
        let (attempt, asked_after_payout): (i32, bool) = sqlx::query_as(
            "UPDATE refund SET ledger_attempts = ledger_attempts + 1, ledger_defect_at = NULL, \
             last_tried_at = now(), line_mode = 'LEDGER', \
             asked_after_payout = COALESCE(asked_after_payout, after_payout) \
             WHERE refund_id = $1 RETURNING ledger_attempts, asked_after_payout",
        )
        .bind(id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(RefundAttempt::Begun(RefundDispatch {
            attempt,
            asked_after_payout,
        }))
    }

    async fn refunds_sent_before(&self) -> Result<Vec<i64>, StoreFailed> {
        sqlx::query_scalar(
            "SELECT refund_id FROM refund \
             WHERE refund_status IN ('REQUESTED', 'NO_WALLET_TO_RECEIVE') AND ledger_attempts > 0 \
               AND line_mode IS DISTINCT FROM 'LEDGER' \
             ORDER BY refund_id LIMIT $1",
        )
        .bind(REFUNDS_SENT_BEFORE_LISTED)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)
    }

    async fn conclude_refund(
        &self,
        id: i64,
        attempt: i32,
        answer: &RefundLedgerAnswer,
    ) -> Result<Option<(Refund, bool)>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(held) = lock_payment_of_refund(&mut transaction, id).await? else {
            return Ok(None);
        };
        if held.status != RefundStatus::Requested {
            return Ok(Some((held, false)));
        }
        let moved = match answer {
            RefundLedgerAnswer::NotAnswered => {
                return Ok(Some((held, false)));
            }
            RefundLedgerAnswer::NotPostable => {
                return of_the_latest_attempt(
                    transaction,
                    held,
                    sqlx::query(concat!(
                        "UPDATE refund SET ledger_defect_at = COALESCE(ledger_defect_at, now()) \
                         WHERE refund_id = $1 AND ledger_attempts = $2 RETURNING ",
                        refund_columns!()
                    ))
                    .bind(id)
                    .bind(attempt),
                )
                .await;
            }
            RefundLedgerAnswer::Recorded {
                entry_key,
                after_payout,
            } => {
                let asked: bool = sqlx::query_scalar(
                    "SELECT asked_after_payout FROM refund WHERE refund_id = $1",
                )
                .bind(id)
                .fetch_one(&mut *transaction)
                .await
                .map_err(failed)?;
                let moved = refund_moved(
                    &mut transaction,
                    sqlx::query(concat!(
                        "UPDATE refund SET refund_status = 'SUCCEEDED', ledger_entry_key = $2, \
                         after_payout = $3, concluded_at = now(), ledger_defect_at = NULL \
                         WHERE refund_id = $1 RETURNING ",
                        refund_columns!()
                    ))
                    .bind(id)
                    .bind(entry_key)
                    .bind(after_payout),
                )
                .await?;
                if asked && !*after_payout {
                    drop_the_quote_the_ledger_does_not_hold(&mut transaction, &moved).await?;
                }
                if !asked && *after_payout {
                    hold_the_payment_the_ledger_paid_out(&mut transaction, &moved).await?;
                }
                moved
            }
            RefundLedgerAnswer::Refused(refusal) => {
                give_back(&mut transaction, &held).await?;
                refund_moved(
                    &mut transaction,
                    sqlx::query(concat!(
                        "UPDATE refund SET refund_status = 'REFUSED', refusal_reason = $2, \
                         concluded_at = now(), ledger_defect_at = NULL WHERE refund_id = $1 RETURNING ",
                        refund_columns!()
                    ))
                    .bind(id)
                    .bind(refusal.as_str()),
                )
                .await?
            }
            RefundLedgerAnswer::NoWalletToReceive => {
                refund_moved(
                    &mut transaction,
                    sqlx::query(concat!(
                        "UPDATE refund SET refund_status = 'NO_WALLET_TO_RECEIVE', \
                         ledger_defect_at = NULL WHERE refund_id = $1 RETURNING ",
                        refund_columns!()
                    ))
                    .bind(id),
                )
                .await?
            }
        };
        webhooks::publish_refund_event(&mut transaction, Some(held.status), &moved).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some((moved, true)))
    }

    async fn refund_sweep_next(
        &self,
        retry_after: Duration,
        swept: &[i64],
    ) -> Result<Option<Refund>, StoreFailed> {
        self.row(
            sqlx::query(concat!(
                "UPDATE refund SET sweep_attempts = sweep_attempts + 1, last_tried_at = now() \
                 WHERE refund_id = (SELECT refund_id FROM refund \
                                    WHERE refund_status = 'REQUESTED' AND ledger_defect_at IS NULL \
                                      AND (last_tried_at IS NULL OR last_tried_at <= now() - make_interval(secs => $1)) \
                                      AND refund_id <> ALL($2) \
                                    ORDER BY refund_id LIMIT 1 FOR UPDATE SKIP LOCKED) \
                 RETURNING ",
                refund_columns!()
            ))
            .bind(retry_after.as_secs_f64())
            .bind(swept),
        )
        .await?
        .as_ref()
        .map(refund)
        .transpose()
    }

    async fn refunds_of_payment(
        &self,
        payment_id: i64,
        merchant: Option<&MembershipId>,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Option<Vec<Refund>>, StoreFailed> {
        let found = self
            .row(
                sqlx::query(
                    "SELECT payment_id FROM payment \
                     WHERE payment_id = $1 AND ($2::bigint IS NULL OR franchise_id = $2)",
                )
                .bind(payment_id)
                .bind(merchant.map(MembershipId::number)),
            )
            .await?;
        if found.is_none() {
            return Ok(None);
        }
        self.rows(
            sqlx::query(select_refunds_where!(
                "payment_id = $1 AND ($2::bigint IS NULL OR refund_id < $2) \
                 ORDER BY refund_id DESC LIMIT $3"
            ))
            .bind(payment_id)
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(refund)
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
    }

    async fn refunds_of_merchant(
        &self,
        merchant: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<Refund>, StoreFailed> {
        self.rows(
            sqlx::query(select_refunds_where!(
                "merchant_id = $1 AND ($2::bigint IS NULL OR refund_id < $2) \
                 ORDER BY refund_id DESC LIMIT $3"
            ))
            .bind(merchant.number())
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(refund)
        .collect()
    }

    async fn refunds_in(
        &self,
        status: RefundStatus,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<Refund>, StoreFailed> {
        self.rows(
            sqlx::query(select_refunds_where!(
                "refund_status = $1 AND ($2::bigint IS NULL OR refund_id < $2) \
                 ORDER BY refund_id DESC LIMIT $3"
            ))
            .bind(status.as_str())
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(refund)
        .collect()
    }

    async fn open_refunds(&self) -> Result<OpenRefunds, StoreFailed> {
        let row = self
            .row(sqlx::query(
                "SELECT count(*) FILTER (WHERE refund_status = 'REQUESTED') AS requested, \
                 coalesce(extract(epoch FROM now() - min(requested_at) FILTER (WHERE refund_status = 'REQUESTED')), 0)::bigint AS requested_age, \
                 count(*) FILTER (WHERE refund_status = 'NO_WALLET_TO_RECEIVE') AS no_wallet, \
                 coalesce(extract(epoch FROM now() - min(requested_at) FILTER (WHERE refund_status = 'NO_WALLET_TO_RECEIVE')), 0)::bigint AS no_wallet_age, \
                 count(*) FILTER (WHERE refund_status = 'AWAITING_APPROVAL') AS awaiting, \
                 coalesce(extract(epoch FROM now() - min(requested_at) FILTER (WHERE refund_status = 'AWAITING_APPROVAL')), 0)::bigint AS awaiting_age \
                 FROM refund WHERE refund_status IN ('REQUESTED', 'NO_WALLET_TO_RECEIVE', 'AWAITING_APPROVAL')",
            ))
            .await?
            .ok_or_else(|| unreadable("refund_status"))?;
        let whole = |column: &str| row.try_get::<i64, _>(column).map_err(failed);
        Ok(OpenRefunds {
            requested: whole("requested")?,
            oldest_requested_age_seconds: whole("requested_age")?,
            no_wallet_to_receive: whole("no_wallet")?,
            oldest_no_wallet_age_seconds: whole("no_wallet_age")?,
            awaiting_approval: whole("awaiting")?,
            oldest_awaiting_approval_age_seconds: whole("awaiting_age")?,
        })
    }

    async fn start_refund_close(
        &self,
        id: i64,
        reason: &Reason,
    ) -> Result<RefundActed, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(held) = lock_payment_of_refund(&mut transaction, id).await? else {
            return Ok(RefundActed::NotWaiting);
        };
        if held.status != RefundStatus::NoWalletToReceive {
            return Ok(RefundActed::NotWaiting);
        }
        if reason.reference.is_none() {
            return Ok(RefundActed::EvidenceRequired);
        }
        keep_refund_action(&mut transaction, &held, REFUND_CLOSE_STARTED, reason).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(RefundActed::Acted(Box::new(held)))
    }

    async fn note_refund_action(
        &self,
        id: i64,
        action: StaffRefundAction,
        reason: &Reason,
    ) -> Result<RefundActed, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(held) = lock_payment_of_refund(&mut transaction, id).await? else {
            return Ok(RefundActed::NotWaiting);
        };
        if held.status == RefundStatus::NoWalletToReceive && reason.reference.is_none() {
            return Ok(RefundActed::EvidenceRequired);
        }
        if action == StaffRefundAction::AskAgain
            && sent_before_the_turn(&mut transaction, id).await?
        {
            return Ok(RefundActed::NotWaiting);
        }
        let acted = match (action, held.status) {
            (
                StaffRefundAction::AskAgain,
                RefundStatus::NoWalletToReceive | RefundStatus::Requested,
            ) => {
                refund_moved(
                    &mut transaction,
                    sqlx::query(concat!(
                        "UPDATE refund SET refund_status = 'REQUESTED', last_tried_at = now(), \
                         ledger_defect_at = NULL WHERE refund_id = $1 RETURNING ",
                        refund_columns!()
                    ))
                    .bind(id),
                )
                .await?
            }
            (StaffRefundAction::Close, RefundStatus::NoWalletToReceive) => {
                give_back(&mut transaction, &held).await?;
                refund_moved(
                    &mut transaction,
                    sqlx::query(concat!(
                        "UPDATE refund SET refund_status = 'REFUSED', refusal_reason = $2, \
                         concluded_at = now() WHERE refund_id = $1 RETURNING ",
                        refund_columns!()
                    ))
                    .bind(id)
                    .bind(RefundRefusal::ClosedByStaff.as_str()),
                )
                .await?
            }
            _ => return Ok(RefundActed::NotWaiting),
        };
        keep_refund_action(&mut transaction, &held, action.as_str(), reason).await?;
        webhooks::publish_refund_event(&mut transaction, Some(held.status), &acted).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(RefundActed::Acted(Box::new(acted)))
    }

    async fn decide_approval(
        &self,
        id: i64,
        decision: ApprovalDecision,
        reason: &Reason,
    ) -> Result<RefundActed, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(held) = lock_payment_of_refund(&mut transaction, id).await? else {
            return Ok(RefundActed::NotWaiting);
        };
        if held.status != RefundStatus::AwaitingApproval {
            return Ok(RefundActed::NotWaiting);
        }
        if decision == ApprovalDecision::Approve
            && held.requester == Requester::Staff(reason.staff.clone())
        {
            return Ok(RefundActed::ApproverIsRequester);
        }
        let decided = match decision {
            ApprovalDecision::Approve => {
                refund_moved(
                    &mut transaction,
                    sqlx::query(concat!(
                        "UPDATE refund SET refund_status = 'REQUESTED', last_tried_at = now() \
                         WHERE refund_id = $1 RETURNING ",
                        refund_columns!()
                    ))
                    .bind(id),
                )
                .await?
            }
            ApprovalDecision::Refuse => {
                give_back(&mut transaction, &held).await?;
                refund_moved(
                    &mut transaction,
                    sqlx::query(concat!(
                        "UPDATE refund SET refund_status = 'REFUSED', refusal_reason = $2, \
                         concluded_at = now() WHERE refund_id = $1 RETURNING ",
                        refund_columns!()
                    ))
                    .bind(id)
                    .bind(RefundRefusal::RefusedByApprover.as_str()),
                )
                .await?
            }
        };
        sqlx::query(
            "INSERT INTO refund_approval \
             (refund_id, payment_id, merchant_id, amount, requester_kind, requester, decision, \
              changed_by, staff, reason_code, reason, reference) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'STAFF', $8, $9, $10, $11)",
        )
        .bind(id)
        .bind(held.payment_id)
        .bind(held.merchant.number())
        .bind(held.split.amount)
        .bind(held.requester.kind())
        .bind(held.requester.name())
        .bind(decision.as_str())
        .bind(&reason.staff)
        .bind(reason.code.as_str())
        .bind(&reason.note)
        .bind(&reason.reference)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        webhooks::publish_refund_event(&mut transaction, Some(held.status), &decided).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(RefundActed::Acted(Box::new(decided)))
    }

    async fn refund_controls(
        &self,
        merchant: &MembershipId,
    ) -> Result<RefundControls, StoreFailed> {
        let row = self
            .row(
                sqlx::query(
                    "SELECT refunds_enabled, daily_amount_limit, daily_count_limit \
                     FROM merchant_refund_control WHERE merchant_id = $1",
                )
                .bind(merchant.number()),
            )
            .await?;
        refund_controls(row.as_ref())
    }

    async fn change_refund_controls(
        &self,
        merchant: &MembershipId,
        controls: RefundControls,
        reason: &Reason,
    ) -> Result<RefundControlChange, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query(
            "INSERT INTO merchant_refund_control (merchant_id, refunds_enabled, changed_at) \
             VALUES ($1, true, now()) ON CONFLICT (merchant_id) DO NOTHING",
        )
        .bind(merchant.number())
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let before = sqlx::query(
            "SELECT refunds_enabled, daily_amount_limit, daily_count_limit \
             FROM merchant_refund_control WHERE merchant_id = $1 FOR UPDATE",
        )
        .bind(merchant.number())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        let before = refund_controls(before.as_ref())?;
        sqlx::query(
            "UPDATE merchant_refund_control SET refunds_enabled = $2, daily_amount_limit = $3, \
             daily_count_limit = $4, changed_at = now() WHERE merchant_id = $1",
        )
        .bind(merchant.number())
        .bind(controls.refunds_enabled)
        .bind(controls.daily_amount_limit)
        .bind(controls.daily_count_limit)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let change = sqlx::query(
            "INSERT INTO merchant_refund_control_change \
             (merchant_id, refunds_enabled_before, refunds_enabled, daily_amount_limit_before, \
              daily_amount_limit, daily_count_limit_before, daily_count_limit, changed_by, staff, \
              reason_code, reason, reference) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'STAFF', $8, $9, $10, $11) RETURNING *",
        )
        .bind(merchant.number())
        .bind(before.refunds_enabled)
        .bind(controls.refunds_enabled)
        .bind(before.daily_amount_limit)
        .bind(controls.daily_amount_limit)
        .bind(before.daily_count_limit)
        .bind(controls.daily_count_limit)
        .bind(&reason.staff)
        .bind(reason.code.as_str())
        .bind(&reason.note)
        .bind(&reason.reference)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let change = refund_control_change(&change)?;
        transaction.commit().await.map_err(failed)?;
        Ok(change)
    }

    async fn refund_control_changes(
        &self,
        merchant: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<RefundControlChange>, StoreFailed> {
        self.rows(
            sqlx::query(
                "SELECT * FROM merchant_refund_control_change \
                 WHERE merchant_id = $1 AND ($2::bigint IS NULL OR change_id < $2) \
                 ORDER BY change_id DESC LIMIT $3",
            )
            .bind(merchant.number())
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(refund_control_change)
        .collect()
    }

    async fn refund_open(&self, payment_id: i64) -> Result<bool, StoreFailed> {
        sqlx::query_scalar(concat!(
            "SELECT ",
            refund_open!(),
            " FROM payment WHERE payment_id = $1"
        ))
        .bind(payment_id)
        .fetch_optional(self.database.pool())
        .await
        .map(|open: Option<bool>| open.unwrap_or(false))
        .map_err(failed)
    }

    async fn start_payout(&self, payment_id: i64) -> Result<Option<Payment>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(row) = sqlx::query(concat!(
            select_where!("payment_id = $1 AND payment_status = 'PAID'"),
            " FOR UPDATE"
        ))
        .bind(payment_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let mut paid = payment(&row)?;
        let started_for_a_batch: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM payout_preparation WHERE payment_id = $1)",
        )
        .bind(payment_id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        if started_for_a_batch {
            return Ok(None);
        }
        if paid.payout.is_some() {
            compare_the_payout_with_the_ledger(&mut transaction, payment_id).await?;
            transaction.commit().await.map_err(failed)?;
            return Ok(Some(paid));
        }
        if !paid.owes_a_payout() {
            return Ok(None);
        }
        let locked: bool = sqlx::query_scalar(
            "SELECT pg_try_advisory_xact_lock(hashtextextended('merchant-payouts:' || $1, 0))",
        )
        .bind(paid.request.merchant.number())
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        if !locked {
            return Ok(None);
        }
        let row = sqlx::query(concat!(
            "SELECT ",
            refund_open!(),
            " AS refund_open, ",
            owed_to_merchant!("payment.franchise_id"),
            "::bigint AS owed, ",
            owed_by_merchant!("payment.franchise_id", "('SUCCEEDED')"),
            "::bigint AS receivable FROM payment WHERE payment_id = $1"
        ))
        .bind(payment_id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        if row.try_get::<bool, _>("refund_open").map_err(failed)? {
            return Ok(None);
        }
        let owed: i64 = row.try_get("owed").map_err(failed)?;
        let receivable: i64 = row.try_get("receivable").map_err(failed)?;
        let negative = owed < receivable;
        sqlx::query(
            "UPDATE merchant SET negative_balance_since = \
                 CASE WHEN $2 THEN coalesce(negative_balance_since, now()) END \
             WHERE merchant_id = $1 AND (negative_balance_since IS NOT NULL) <> $2",
        )
        .bind(paid.request.merchant.number())
        .bind(negative)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        if negative {
            transaction.commit().await.map_err(failed)?;
            return Ok(None);
        }
        let fee = paid.fee_kept();
        let started = StartedPayout::of(paid.payout_due(), receivable);
        let quote: i64 = sqlx::query_scalar(
            "UPDATE payment SET payout_started_at = coalesce(payout_started_at, now()), \
                                payout_owed = $2, payout_offset = $3, payout_fee = $4, \
                                payout_quote = payout_quote + 1, payout_posted_at = NULL \
             WHERE payment_id = $1 RETURNING payout_quote",
        )
        .bind(payment_id)
        .bind(started.owed)
        .bind(started.offset)
        .bind(fee)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let started = started.quoted(quote, fee);
        compare_the_payout_with_the_ledger(&mut transaction, payment_id).await?;
        transaction.commit().await.map_err(failed)?;
        paid.payout = Some(started);
        Ok(Some(paid))
    }

    async fn negative_balances(
        &self,
        overdue_after: Duration,
    ) -> Result<Vec<NegativeBalance>, StoreFailed> {
        self.negative_listed(overdue_after, None).await
    }
}
