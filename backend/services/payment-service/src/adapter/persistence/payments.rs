use std::time::Duration;

use jaypay_id::PaymentPublicId;
use sqlx::{Row, postgres::PgRow};
use time::OffsetDateTime;

use super::{PgStore, failed, member, payment, swept, unreadable, waiting};
use crate::{
    application::{Claimed, PaymentById, Payments, Sessions, StoreFailed, Swept},
    domain::{
        Bucket, Charge, CheckoutSession, DebitVoiding, FeeRate, KeyDigest, KeyScope, MembershipId,
        NewPayment, NewSession, OrderId, PaidDespiteClose, Payment, PaymentStatus, Period, Price,
        Reason, ReceivedFilter, ReceivedPayment, RequestId, ReturnUrl, Sales, SessionId,
        StatisticsUnit, TimeZoneName,
    },
};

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

macro_rules! given_up {
    ($attempts:literal) => {
        concat!(
            "(payment_status = 'REQUESTED' AND (sweep_attempts >= ",
            $attempts,
            " OR close_requested_at IS NOT NULL))"
        )
    };
}

const CONCLUDE: &str = "UPDATE payment SET payment_status = $2, \
     close_requested_at = CASE WHEN $2 = 'PAID' THEN close_requested_at END, \
     approved_at = CASE WHEN $2 = 'PAID' THEN now() END \
     WHERE payment_id = $1 AND payment_status = 'REQUESTED'";

macro_rules! paid_despite_close {
    () => {
        "(payment_status IN ('PAID', 'SETTLED') AND close_requested_at IS NOT NULL \
          AND close_acknowledged_at IS NULL \
          AND request_price > (SELECT coalesce(sum(refund.amount), 0) FROM refund \
                               WHERE refund.payment_id = payment.payment_id \
                                 AND refund.refund_status = 'SUCCEEDED'))"
    };
}

const PAID_BY_0_23_0_DESPITE_A_CLOSE: &str = "UPDATE payment SET close_requested_at = asked.first_at \
     FROM (SELECT started.payment_id, min(started.acted_at) AS first_at FROM review_action started \
           WHERE started.action = 'CLOSE' AND started.outcome = 'STARTED' \
             AND NOT EXISTS (SELECT 1 FROM review_action retried \
                             WHERE retried.payment_id = started.payment_id \
                               AND retried.action = 'RETRY' \
                               AND retried.action_id > started.action_id) \
           GROUP BY started.payment_id) asked \
     WHERE payment.payment_id = asked.payment_id \
       AND payment.payment_status IN ('PAID', 'SETTLED') \
       AND payment.close_requested_at IS NULL AND payment.close_acknowledged_at IS NULL";

fn paid_despite_close(row: &PgRow) -> Result<PaidDespiteClose, StoreFailed> {
    let text = |column: &str| row.try_get::<Option<String>, _>(column).map_err(failed);
    Ok(PaidDespiteClose {
        payment: payment(row)?,
        close_requested_at: row.try_get("close_requested_at").map_err(failed)?,
        refunded: row.try_get("refunded").map_err(failed)?,
        refund_open: row.try_get("refund_waits").map_err(failed)?,
        closed_by: text("closed_by")?,
        close_reason: text("close_reason")?,
        close_reference: text("close_reference")?,
    })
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
            owed_by_merchant!($merchant, "('REQUESTED', 'AWAITING_APPROVAL', 'SUCCEEDED')"),
            " ELSE false END))"
        )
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

pub const RECEIVED_BY_A_MERCHANT: &str = concat!(
    "SELECT ",
    columns!(),
    ", settlement_hold, ",
    linked_to_a_batch!("(payout_batch.outcome IS NULL OR payout_batch.outcome = 'MOVED')"),
    " AS prepared, ",
    linked_to_a_batch!("payout_batch.return_number IS NOT NULL"),
    " AND NOT ",
    linked_to_a_batch!(
        "(payout_batch.outcome IS NULL OR (payout_batch.outcome = 'MOVED' \
                      AND payout_batch.return_number IS NULL))"
    ),
    " AS payout_returned, ",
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
    balance_negative_of_the_merchant!("$1"),
    " AS balance_negative \
                 FROM payment WHERE franchise_id = $1 \
                   AND ($2::timestamptz IS NULL OR requested_at >= $2) \
                   AND ($3::timestamptz IS NULL OR requested_at < $3) \
                   AND ($4::text IS NULL OR payment_status = $4) \
                   AND ($5::text IS NULL OR order_id = $5) \
                   AND ($6::uuid IS NULL OR public_id = $6) \
                   AND ($7::bigint IS NULL OR payment_id < $7) \
                 ORDER BY payment_id DESC LIMIT $8"
);

fn received_payment(row: &PgRow) -> Result<ReceivedPayment, StoreFailed> {
    let payment = payment(row)?;
    let unpaid = if payment.waits_for_its_payout() {
        Some(waiting(row)?)
    } else {
        None
    };
    Ok(ReceivedPayment {
        payment,
        unpaid,
        payout_returned: row.try_get("payout_returned").map_err(failed)?,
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

impl Sessions for PgStore {
    async fn open(
        &self,
        id: &SessionId,
        order: &NewSession,
        by: &KeyDigest,
        lifetime: Duration,
    ) -> Result<Option<CheckoutSession>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let taken = sqlx::query(
            "SELECT key_id FROM merchant_api_key \
             WHERE key_hash = $1 AND merchant_id = $2 AND $3 = ANY(scopes) \
               AND revoked_at IS NULL FOR SHARE",
        )
        .bind(by.as_bytes())
        .bind(order.merchant.number())
        .bind(KeyScope::Checkout.as_str())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        if taken.is_none() {
            return Ok(None);
        }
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
        .bind(lifetime.as_secs_f64())
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let row = sqlx::query(select_session_where!("merchant_id = $1 AND order_id = $2"))
            .bind(order.merchant.number())
            .bind(order.order_id.as_str())
            .fetch_optional(&mut *transaction)
            .await
            .map_err(failed)?
            .ok_or_else(|| unreadable("session_id"))?;
        let session = checkout_session(&row)?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(session))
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
            select_where!("payment_id = $1 AND "),
            given_up!("$2"),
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

impl PaymentById for PgStore {
    async fn find(&self, id: i64) -> Result<Option<Payment>, StoreFailed> {
        self.payment(sqlx::query(select_where!("payment_id = $1")).bind(id))
            .await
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
                 fee_rate_basis_points, fee, payout, payment_status, requested_at, public_id, \
                 payment_method, currency, order_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, 'REQUESTED', now(), $8, $9, $10, \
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
            .bind(PaymentPublicId::generate())
            .bind(request.method.as_str())
            .bind(request.currency.as_str()),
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
        self.changed(sqlx::query(CONCLUDE).bind(id).bind(outcome.as_str()))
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
        sqlx::query_scalar(concat!(
            "SELECT count(*) FROM payment WHERE ",
            given_up!("$1")
        ))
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
                    ", close_requested_at IS NOT NULL AS close_unfinished FROM payment WHERE ",
                    given_up!("$1"),
                    " AND ($2::timestamptz IS NULL OR (requested_at, payment_id) > ($2, $3)) \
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
        sqlx::query_scalar(concat!(
            "SELECT count(*) FROM payment WHERE ",
            given_up!("$1")
        ))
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

    async fn close_unfinished(&self, id: i64) -> Result<bool, StoreFailed> {
        sqlx::query_scalar(
            "SELECT close_requested_at IS NOT NULL FROM payment WHERE payment_id = $1",
        )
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
                sqlx::query(CONCLUDE)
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

    async fn paid_despite_close_after(
        &self,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<Vec<PaidDespiteClose>, StoreFailed> {
        let (since, id) = after.unzip();
        self.rows(
            sqlx::query(concat!(
                "SELECT ",
                columns!(),
                ", close_requested_at, closed_by, close_reason, close_reference, \
                 (SELECT coalesce(sum(refund.amount), 0)::bigint FROM refund \
                  WHERE refund.payment_id = payment.payment_id \
                    AND refund.refund_status = 'SUCCEEDED') AS refunded, \
                 EXISTS (SELECT 1 FROM refund WHERE refund.payment_id = payment.payment_id \
                         AND refund.refund_status IN ('REQUESTED', 'AWAITING_APPROVAL')) AS refund_waits \
                 FROM payment LEFT JOIN LATERAL \
                 (SELECT staff AS closed_by, reason AS close_reason, reference AS close_reference \
                  FROM review_action WHERE review_action.payment_id = payment.payment_id \
                    AND review_action.action = 'CLOSE' AND review_action.outcome = 'STARTED' \
                  ORDER BY review_action.action_id DESC LIMIT 1) asked ON true \
                 WHERE ",
                paid_despite_close!(),
                " AND ($1::timestamptz IS NULL OR (close_requested_at, payment_id) > ($1, $2)) \
                 ORDER BY close_requested_at, payment_id LIMIT $3"
            ))
            .bind(since)
            .bind(id)
            .bind(limit),
        )
        .await?
        .iter()
        .map(paid_despite_close)
        .collect()
    }

    async fn paid_despite_close_count(&self) -> Result<i64, StoreFailed> {
        sqlx::query_scalar(concat!(
            "SELECT count(*) FROM payment WHERE ",
            paid_despite_close!()
        ))
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)
    }

    async fn acknowledge_paid_despite_close(
        &self,
        id: i64,
        reason: &Reason,
    ) -> Result<Option<Payment>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SELECT 1 FROM payment WHERE payment_id = $1 FOR UPDATE")
            .bind(id)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let Some(row) = sqlx::query(concat!(
            "UPDATE payment SET close_acknowledged_at = now() WHERE payment_id = $1 AND ",
            paid_despite_close!(),
            " RETURNING ",
            columns!()
        ))
        .bind(id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let acknowledged = payment(&row)?;
        sqlx::query(
            "INSERT INTO review_action \
             (payment_id, action, status_before, reason_code, reason, reference, staff) \
             VALUES ($1, 'ACKNOWLEDGE_PAID_DESPITE_CLOSE', $2, $3, $4, $5, $6)",
        )
        .bind(id)
        .bind(acknowledged.status.as_str())
        .bind(reason.code.as_str())
        .bind(&reason.note)
        .bind(&reason.reference)
        .bind(&reason.staff)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(acknowledged))
    }

    async fn find_what_0_23_0_paid_despite_a_close(&self) -> Result<bool, StoreFailed> {
        self.changed(sqlx::query(PAID_BY_0_23_0_DESPITE_A_CLOSE))
            .await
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
                                           AND close_requested_at IS NULL \
                                           AND requested_at < now() - make_interval(secs => $2 * (sweep_attempts + 1)) \
                                           AND payment_id <> ALL($3) \
                                         LIMIT 1 FOR UPDATE SKIP LOCKED) \
                     RETURNING ",
                    columns!(),
                    ", close_requested_at IS NOT NULL AS close_unfinished"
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

    async fn received(
        &self,
        filter: &ReceivedFilter,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ReceivedPayment>, StoreFailed> {
        self.rows(
            sqlx::query(RECEIVED_BY_A_MERCHANT)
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
