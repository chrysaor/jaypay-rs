use jaypay_business_zone::BusinessZone;
use jaypay_common::{database::Database, metrics::Gauge};
use jaypay_id::PaymentPublicId;
use sqlx::{Row, migrate::Migrator, postgres::PgRow};
use time::OffsetDateTime;
use tracing::error;

use crate::{
    adapter::metrics::{MerchantReconciliationGauges, UnpaidGauges},
    application::{
        Admitted, ApiKeys, MerchantReconciliations, Merchants, Payouts, StoreFailed, Swept,
        UnpaidPage,
    },
    domain::{
        Admission, AdmissionRequest, BankAccount, BankRefusal, BatchPayout, BusinessNumber,
        ChangedBy, Charge, CloseOutcome, CoveredPayment, Currency, ENROLLED, ENROLLED_REASON,
        Equation, FeeRate, FirstPayoutAccount, IssuedKey, KeyAction, KeyChange, KeyDigest,
        KeyHolder, KeyScope, MembershipId, Merchant, MerchantPayments, MerchantPayout,
        MerchantPayouts, MerchantReconciliation, MerchantStanding, MerchantStatus, Mismatch,
        NewPayment, NewPayoutAccountNeeded, OrderId, Payment, PaymentBooks, PaymentMethod,
        PaymentStatus, Payout, PayoutAccountId, PayoutAttempt, PayoutStatus, Period, Price, Reason,
        ReconcileEvery, ReconcileSchedule, RecordedChange, Refunded, RepresentativeName, RequestId,
        ReturnWalkPlace, ReturnsTold, ScheduleChange, SettlementHold, StartedPayout,
        StoredMismatch, Term, TermChange, UnpaidOfReason, UnpaidPayment, UnpaidReason,
        WaitingAlike, ledger_check::cut, payout_batch::BatchOutcome, unpaid_by_reason,
    },
};

mod authority;
mod exports;
pub use exports::PAYOUTS_SELECTED;
mod public_ids;
mod webhooks;

pub use batches::MERCHANTS_DUE;
pub use payments::RECEIVED_BY_A_MERCHANT;
pub use public_ids::PublicIdFill;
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

mod batches;
mod payments;
mod refunds;

macro_rules! paid_and_not_paid_out {
    () => {
        concat!(
            "SELECT ",
            columns!(),
            ", settlement_hold, ",
            linked_to_a_batch!("(payout_batch.outcome IS NULL OR payout_batch.outcome = 'MOVED')"),
            " AS prepared, ",
            quoted_outside_the_batches!(),
            " AS quoted_outside_the_batches, ",
            merchant_is_paid!("payment.franchise_id"),
            " AS merchant_is_paid, ",
            merchant_mismatched!("payment.franchise_id"),
            " AS merchant_held, ",
            merchant_stop_named!("payment.franchise_id"),
            " AS merchant_stopped, ",
            refund_open!(),
            " AS refund_open, ",
            balance_negative_of_an_unpaid_payment!(),
            " AS balance_negative \
                 FROM payment WHERE payment_status = 'PAID' \
                   AND (payout_owed IS NOT NULL OR payout - refunded_amount + refunded_fee > 0)"
        )
    };
}

macro_rules! what_a_reason_is_read_from {
    () => {
        "settlement_hold, prepared, quoted_outside_the_batches, merchant_is_paid, merchant_held, \
         merchant_stopped, refund_open, balance_negative"
    };
}

pub const PAID_AND_NOT_PAID_OUT: &str = concat!(
    paid_and_not_paid_out!(),
    " AND ($1::bigint IS NULL OR payment.payment_id > $1) ORDER BY payment.payment_id LIMIT $2"
);

pub const UNPAID_COUNTED: &str = concat!(
    "SELECT ",
    what_a_reason_is_read_from!(),
    ", ROW(",
    what_a_reason_is_read_from!(),
    ")::text AS alike, count(*) AS payments, \
     min(coalesce(approved_at, requested_at)) AS oldest_paid_at FROM (",
    paid_and_not_paid_out!(),
    ") unpaid GROUP BY ",
    what_a_reason_is_read_from!()
);

pub const UNPAID_PAGE: &str = concat!(
    "SELECT * FROM (",
    paid_and_not_paid_out!(),
    ") unpaid WHERE ($1::text[] IS NULL OR ROW(",
    what_a_reason_is_read_from!(),
    ")::text = ANY($1)) \
     AND ($2::timestamptz IS NULL OR (requested_at, payment_id) > ($2, $3::bigint)) \
     ORDER BY requested_at, payment_id LIMIT $4"
);

pub const OLD_PAYOUTS_OF_A_STATUS: &str = "\
SELECT payout.payout_id, payout.public_id, payout.merchant_id, payout.amount, payout.bank_name, \
       payout.bank_account_number, payout.payout_status, payout.requested_at, payout.answered_at, \
       payout.refusal_code, payout.refusal_message, payout.acknowledged_at, \
       payout.payment_id, payout.attempt, payment.payment_status, \
       NOT EXISTS (SELECT 1 FROM old_payout later \
                   WHERE later.payment_id = payout.payment_id \
                     AND later.attempt > payout.attempt) AS last_attempt, \
       (SELECT review_action.outcome FROM review_action \
        WHERE review_action.payout_id = payout.payout_id AND review_action.outcome IS NOT NULL \
        ORDER BY review_action.action_id DESC LIMIT 1) AS outcome \
FROM old_payout payout JOIN payment ON payment.payment_id = payout.payment_id \
WHERE payout.payout_status = $1 AND ($2::bigint IS NULL OR payout.payout_id < $2) \
ORDER BY payout.payout_id DESC LIMIT $3";

pub const OLD_PAYOUTS_OF_A_MERCHANT: &str = "SELECT payout_id, public_id, request_id, amount, bank_name, bank_account_number, payout_status, \
                 refusal_code, requested_at, answered_at, \
                 ARRAY[payment_id] AS payment_ids, \
     ARRAY(SELECT payment.public_id FROM payment \
           WHERE payment.payment_id = payout.payment_id) AS payment_public_ids, \
     ARRAY[attempt] AS attempts \
     FROM old_payout payout WHERE merchant_id = $1 \
                   AND ($2::timestamptz IS NULL OR requested_at >= $2) \
                   AND ($3::timestamptz IS NULL OR requested_at < $3) \
                   AND ($4::bigint IS NULL OR payout_id < $4) \
                 ORDER BY payout_id DESC LIMIT $5";

pub const PAYMENT_BOOKS: &str = "SELECT franchise_id, \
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
                          (coalesce(batches.taken, false) OR EXISTS (SELECT 1 FROM old_payout \
                      WHERE old_payout.payment_id = payment.payment_id)) AS tried, \
              (SELECT count(*) FROM old_payout \
               WHERE old_payout.payment_id = payment.payment_id \
                 AND old_payout.payout_status = ANY($1)) + coalesce(batches.moved, 0) AS paid_payouts, \
              (SELECT count(*) FROM old_payout \
               WHERE old_payout.payment_id = payment.payment_id \
                 AND old_payout.payout_status = 'CLOSED_BUT_PAID' \
                 AND old_payout.acknowledged_at IS NOT NULL) AS acknowledged_closed_but_paid \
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
                              sum(merchant_share) FILTER (WHERE refund_status = 'AWAITING_APPROVAL' \
                                                            AND NOT after_payout) AS shares_unrecorded, \
                              sum(fee_back) FILTER (WHERE refund_status = 'REQUESTED') AS fees_back_in_flight, \
                              sum(fee_back) FILTER (WHERE refund_status = 'AWAITING_APPROVAL') AS fees_back_unrecorded, \
                              count(*) FILTER (WHERE refund_status = 'SUCCEEDED' AND merchant_share > 0) AS refund_entries, \
                              count(*) FILTER (WHERE refund_status = 'REQUESTED' AND merchant_share > 0) AS refund_entries_in_flight, \
                              sum(merchant_share) FILTER (WHERE refund_status <> 'REFUSED' AND after_payout) AS after_shares, \
                              sum(merchant_share) FILTER (WHERE refund_status = 'SUCCEEDED' AND after_payout) AS after_shares_recorded, \
                              sum(merchant_share) FILTER (WHERE refund_status = 'REQUESTED' AND after_payout) AS after_shares_in_flight, \
                              sum(merchant_share) FILTER (WHERE refund_status = 'REQUESTED' AND after_payout AND line_mode = 'LEDGER') AS after_shares_undecided \
                       FROM refund WHERE refund.payment_id = payment.payment_id) refunds ON true) counted \
             GROUP BY franchise_id";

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

    fn report_unpaid(&self, counted: &[CountedAlike]) -> Vec<UnpaidOfReason> {
        let waiting: Vec<WaitingAlike> = counted.iter().map(|counted| counted.waiting).collect();
        let by_reason = unpaid_by_reason(&waiting, &self.zone, OffsetDateTime::now_utc());
        self.unpaid.report(by_reason.clone());
        by_reason
    }

    pub(super) async fn open_mismatches(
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

fn payout_status(row: &PgRow, column: &str) -> Result<Option<PayoutStatus>, StoreFailed> {
    row.try_get::<Option<String>, _>(column)
        .map_err(failed)?
        .map(|status| PayoutStatus::parse(&status).ok_or_else(|| unreadable(column)))
        .transpose()
}

fn unpaid_payment(row: &PgRow) -> Result<UnpaidPayment, StoreFailed> {
    let reason = waiting(row)?;
    let prepared: bool = row.try_get("prepared").map_err(failed)?;
    Ok(UnpaidPayment {
        payment: payment(row)?,
        reason,
        payout_prepared: prepared,
    })
}

struct CountedAlike {
    alike: String,
    waiting: WaitingAlike,
}

fn counted_alike(rows: &[PgRow]) -> Result<Vec<CountedAlike>, StoreFailed> {
    rows.iter()
        .map(|row| {
            Ok(CountedAlike {
                alike: row.try_get("alike").map_err(failed)?,
                waiting: WaitingAlike {
                    reason: waiting(row)?,
                    payments: row.try_get("payments").map_err(failed)?,
                    oldest_paid_at: row.try_get("oldest_paid_at").map_err(failed)?,
                },
            })
        })
        .collect()
}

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

impl Merchants for PgStore {
    async fn admit(
        &self,
        request: &AdmissionRequest,
        account_registration: i64,
        fee_rate: FeeRate,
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
        if stored {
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
        sqlx::query(
            "INSERT INTO review_action \
             (payment_id, action, status_before, reason_code, reason, reference, staff) \
             VALUES ($1, 'SETTLE_AGAIN', $2, $3, $4, $5, $6)",
        )
        .bind(payment_id)
        .bind(&held)
        .bind(reason.code.as_str())
        .bind(&reason.note)
        .bind(&reason.reference)
        .bind(&reason.staff)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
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

    async fn unpaid_by_reason(&self) -> Result<Vec<UnpaidOfReason>, StoreFailed> {
        let counted = counted_alike(&self.rows(sqlx::query(UNPAID_COUNTED)).await?)?;
        Ok(self.report_unpaid(&counted))
    }

    async fn unpaid_page(
        &self,
        reason: Option<UnpaidReason>,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<UnpaidPage, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let counted = counted_alike(
            &sqlx::query(UNPAID_COUNTED)
                .fetch_all(&mut *transaction)
                .await
                .map_err(failed)?,
        )?;
        let of_the_reason: Option<Vec<&str>> = reason.map(|reason| {
            counted
                .iter()
                .filter(|counted| counted.waiting.reason == reason)
                .map(|counted| counted.alike.as_str())
                .collect()
        });
        let rows = sqlx::query(UNPAID_PAGE)
            .bind(of_the_reason)
            .bind(after.map(|(requested_at, _)| requested_at))
            .bind(after.map(|(_, payment_id)| payment_id))
            .bind(limit)
            .fetch_all(&mut *transaction)
            .await
            .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        let payments = rows.iter().map(unpaid_payment).collect::<Result<_, _>>()?;
        Ok(UnpaidPage::of(
            payments,
            reason,
            &self.report_unpaid(&counted),
        ))
    }

    async fn payouts(
        &self,
        status: PayoutStatus,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<Payout>, StoreFailed> {
        self.rows(
            sqlx::query(OLD_PAYOUTS_OF_A_STATUS)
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

    async fn payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<MerchantPayout>, StoreFailed> {
        self.rows(
            sqlx::query(OLD_PAYOUTS_OF_A_MERCHANT)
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
        let rows = sqlx::query(PAYMENT_BOOKS)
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
