use std::time::Duration;

use jaypay_id::PaymentPublicId;
use sqlx::{Row, postgres::PgRow};
use time::OffsetDateTime;

use super::{PgStore, Transaction, batches, failed, member, payment, unreadable, waiting};
use crate::{
    application::{Payouts, StoreFailed, UnpaidPage},
    domain::{
        BankAccount, BankRefusal, BatchPayout, CloseOutcome, CoveredPayment, MembershipId,
        MerchantPayout, NegativeBalance, Payment, PaymentStatus, Payout, PayoutAttempt,
        PayoutStatus, Period, QuoteDiscard, Reason, ReturnWalkPlace, ReturnsTold, SettlementHold,
        UnpaidOfReason, UnpaidPayment, UnpaidReason, WaitingAlike, ledger_check::cut,
        payout_batch::BatchOutcome, unpaid_by_reason,
    },
};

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
                                AND refund.refund_status IN ('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED') \
                                AND (NOT $2 OR refund.refund_status = 'SUCCEEDED' \
                                     OR refund.line_mode = 'LEGACY' \
                                     OR (refund.line_mode IS NULL AND refund.ledger_attempts > 0)))"
        )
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

const QUOTE_OF_A_PAYMENT_THAT_WAS_PAID_OUT: &str = "UPDATE payment SET payout_owed = payout - refunded_amount + refunded_fee, payout_offset = 0, \
                                payout_fee = fee - refunded_fee, payout_quote = payout_quote + 1 \
             WHERE payment_id = $1 AND payout_owed IS NULL \
               AND (payout_started_at IS NOT NULL OR payment_status = 'SETTLED' \
                    OR EXISTS (SELECT 1 FROM old_payout WHERE old_payout.payment_id = payment.payment_id))";

const DISCARD_THE_QUOTE_OF_NO_BATCH: &str = discard_the_quote_where!(
    "NOT EXISTS (SELECT 1 FROM old_payout WHERE old_payout.payment_id = payment.payment_id)"
);

impl PgStore {
    fn report_unpaid(&self, counted: &[CountedAlike]) -> Vec<UnpaidOfReason> {
        let waiting: Vec<WaitingAlike> = counted.iter().map(|counted| counted.waiting).collect();
        let by_reason = unpaid_by_reason(&waiting, &self.zone, OffsetDateTime::now_utc());
        self.unpaid.report(by_reason.clone());
        by_reason
    }

    pub(super) async fn negative_listed(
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
                "('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED')"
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
                "('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED')"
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
}

fn payout_status(row: &PgRow, column: &str) -> Result<Option<PayoutStatus>, StoreFailed> {
    row.try_get::<Option<String>, _>(column)
        .map_err(failed)?
        .map(|status| PayoutStatus::parse(&status).ok_or_else(|| unreadable(column)))
        .transpose()
}

pub(super) fn unpaid_payment(row: &PgRow) -> Result<UnpaidPayment, StoreFailed> {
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

pub(super) async fn quote_what_was_paid_out(
    transaction: &mut Transaction<'_>,
    payment_id: i64,
) -> Result<(), StoreFailed> {
    sqlx::query(QUOTE_OF_A_PAYMENT_THAT_WAS_PAID_OUT)
        .bind(payment_id)
        .execute(&mut **transaction)
        .await
        .map(drop)
        .map_err(failed)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum QuoteDroppedFor {
    StaleAnswer,
    RefundBeforeThePayout,
}

pub(super) async fn discard_the_quote(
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
    sqlx::query(if of_the_batches {
        discard_the_quote_where!(
            "EXISTS (SELECT 1 FROM payout_preparation started \
                     WHERE started.payment_id = payment.payment_id AND started.claimed_at IS NULL \
                       AND started.batch_source IN ('QUOTE', 'RAISE'))"
        )
    } else {
        DISCARD_THE_QUOTE_OF_NO_BATCH
    })
    .bind(payment_id)
    .bind(by_refund)
    .execute(&mut **transaction)
    .await
    .map(|done| done.rows_affected() == 1)
    .map_err(failed)
}

pub(super) async fn hold_for_the_side_of_a_refund(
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

    async fn negative_balances(
        &self,
        overdue_after: Duration,
    ) -> Result<Vec<NegativeBalance>, StoreFailed> {
        self.negative_listed(overdue_after, None).await
    }
}
