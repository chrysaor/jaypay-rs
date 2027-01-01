use sqlx::{Row, postgres::PgRow};
use time::OffsetDateTime;
use tracing::error;

use super::{PgStore, failed, unreadable};
use crate::{
    application::{MerchantReconciliations, StoreFailed},
    domain::{
        Equation, MembershipId, MerchantPayments, MerchantReconciliation, Mismatch, PaymentBooks,
        PayoutStatus, Reason, ReconcileEvery, ReconcileSchedule, ScheduleChange, StoredMismatch,
    },
};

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

impl PgStore {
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
