use std::time::Duration;

use jaypay_id::RefundPublicId;
use sqlx::{Row, postgres::PgRow};
use time::OffsetDateTime;
use tracing::{error, info};

use super::{
    PgStore, SqlQuery, Transaction, currency, failed, member, order_id, payment, unreadable,
    webhooks,
};
use crate::{
    application::{REFUND_ASK_AGAIN, RefundActed, Refunds, StoreFailed},
    domain::{
        ApprovalDecision, ApprovalReason, AskedRefund, MembershipId, NegativeBalance, OpenRefunds,
        REFUNDS_SENT_BEFORE_LISTED, Reason, ReasonCode, Refund, RefundAsked, RefundAttempt,
        RefundControlChange, RefundControls, RefundDispatch, RefundLedgerAnswer, RefundPolicy,
        RefundReason, RefundRefusal, RefundSplit, RefundStatus, RefundUsage, Requester,
        SettlementHold,
    },
};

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

macro_rules! refund_columns {
    () => {
        "refund_id, refund.public_id, payment_id, merchant_id, payer_id, idempotency_key, asked_amount, \
         expected_refundable_amount, amount, fee_back, merchant_share, reason, memo, requester_kind, \
         requester, refund_status, refusal_reason, ledger_entry_key, requested_at, concluded_at, \
         sweep_attempts, after_payout, reference, approval_reason, ledger_defect_at, \
         (SELECT payment.order_id FROM payment WHERE payment.payment_id = refund.payment_id) AS order_id, \
         (SELECT payment.public_id FROM payment WHERE payment.payment_id = refund.payment_id) AS payment_public_id, \
         (SELECT payment.currency FROM payment WHERE payment.payment_id = refund.payment_id) AS currency"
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

pub const WHAT_PROVES_THE_QUOTE: &str = "SELECT payment_status, payout_owed IS NOT NULL, \
                payment_status = 'SETTLED' OR payout_posted_at IS NOT NULL \
                OR EXISTS (SELECT 1 FROM old_payout WHERE old_payout.payment_id = payment.payment_id) \
                OR EXISTS (SELECT 1 FROM refund WHERE refund.payment_id = payment.payment_id \
                             AND refund.after_payout AND refund.refund_status = 'SUCCEEDED') \
         FROM payment WHERE payment_id = $1";

pub const QUOTE_OF_A_PAYMENT_THAT_WAS_PAID_OUT: &str = "UPDATE payment SET payout_owed = payout - refunded_amount + refunded_fee, payout_offset = 0, \
                                payout_fee = fee - refunded_fee, payout_quote = payout_quote + 1 \
             WHERE payment_id = $1 AND payout_owed IS NULL \
               AND (payout_started_at IS NOT NULL OR payment_status = 'SETTLED' \
                    OR EXISTS (SELECT 1 FROM old_payout WHERE old_payout.payment_id = payment.payment_id))";

pub const DISCARD_THE_QUOTE_OF_NO_BATCH: &str = discard_the_quote_where!(
    "NOT EXISTS (SELECT 1 FROM old_payout WHERE old_payout.payment_id = payment.payment_id)"
);

impl PgStore {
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
        currency: currency(row)?,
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
    let discarded = sqlx::query(if of_the_batches {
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
    .map_err(failed)?;
    if discarded && by_refund {
        sqlx::query(
            "UPDATE refund SET after_payout = false \
             WHERE payment_id = $1 AND after_payout \
               AND refund_status IN ('REQUESTED', 'AWAITING_APPROVAL')",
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
    let (status, quoted, proven): (String, bool, bool) = sqlx::query_as(WHAT_PROVES_THE_QUOTE)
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
           AND refund_status IN ('REQUESTED', 'SUCCEEDED')",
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
        sqlx::query(QUOTE_OF_A_PAYMENT_THAT_WAS_PAID_OUT)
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
                let amount = asked.amount.unwrap_or(paid.left_of_the_price()).max(0);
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
             WHERE refund_status = 'REQUESTED' AND ledger_attempts > 0 \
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
                 count(*) FILTER (WHERE refund_status = 'AWAITING_APPROVAL') AS awaiting, \
                 coalesce(extract(epoch FROM now() - min(requested_at) FILTER (WHERE refund_status = 'AWAITING_APPROVAL')), 0)::bigint AS awaiting_age \
                 FROM refund WHERE refund_status IN ('REQUESTED', 'AWAITING_APPROVAL')",
            ))
            .await?
            .ok_or_else(|| unreadable("refund_status"))?;
        let whole = |column: &str| row.try_get::<i64, _>(column).map_err(failed);
        Ok(OpenRefunds {
            requested: whole("requested")?,
            oldest_requested_age_seconds: whole("requested_age")?,
            awaiting_approval: whole("awaiting")?,
            oldest_awaiting_approval_age_seconds: whole("awaiting_age")?,
        })
    }

    async fn ask_refund_again(&self, id: i64, reason: &Reason) -> Result<RefundActed, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(held) = lock_payment_of_refund(&mut transaction, id).await? else {
            return Ok(RefundActed::NotWaiting);
        };
        if held.status != RefundStatus::Requested
            || sent_before_the_turn(&mut transaction, id).await?
        {
            return Ok(RefundActed::NotWaiting);
        }
        let acted = refund_moved(
            &mut transaction,
            sqlx::query(concat!(
                "UPDATE refund SET last_tried_at = now(), ledger_defect_at = NULL \
                 WHERE refund_id = $1 RETURNING ",
                refund_columns!()
            ))
            .bind(id),
        )
        .await?;
        keep_refund_action(&mut transaction, &held, REFUND_ASK_AGAIN, reason).await?;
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

    async fn negative_balances(
        &self,
        overdue_after: Duration,
    ) -> Result<Vec<NegativeBalance>, StoreFailed> {
        self.negative_listed(overdue_after, None).await
    }
}
