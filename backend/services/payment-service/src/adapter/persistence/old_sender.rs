use sqlx::{PgPool, Row};

use super::failed;
use crate::{
    application::StoreFailed,
    domain::{
        PayoutStatus,
        left_by_the_old_sender::{LeftByTheOldSender, OldSenderLeft},
    },
};

const SCHEMA: &str = "\
SELECT EXISTS (SELECT 1 FROM information_schema.columns \
               WHERE table_schema = current_schema() AND table_name = 'payout_preparation' \
                 AND column_name = 'batch_source') AS knows_the_batches, \
       to_regclass('old_payout') IS NOT NULL AS keeps_the_old_payouts";

macro_rules! left {
    ($of_the_batches:expr, $more:expr) => {
        concat!(
            "SELECT \
             (SELECT count(*) FROM payout WHERE payout_status = ANY($1)) AS old_payout_open, \
             (SELECT count(*) FROM payout WHERE payout_status = 'CLOSED_AS_NOT_PAID' \
                AND closed_without_the_bank AND bank_answered_after_close_at IS NULL) \
               AS old_payout_closed_without_the_bank, \
             (SELECT count(*) FROM payout \
              WHERE payout_status IN ('CLOSED_BUT_PAID', 'PAID_DESPITE_REFUSAL') \
                AND acknowledged_at IS NULL) AS old_payout_not_acknowledged, \
             (SELECT count(*) FROM payout JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
              WHERE payout.payout_status = 'CLOSED_BUT_PAID' AND payout.claim_booked_at IS NULL \
                AND EXISTS (SELECT 1 FROM payout_payment other \
                            JOIN payout landed ON landed.payout_id = other.payout_id \
                            WHERE other.payment_id = payout_payment.payment_id \
                              AND landed.payout_id <> payout.payout_id \
                              AND (landed.payout_status IN ('PAID', 'PAID_DESPITE_REFUSAL', 'CLOSED_AS_PAID') \
                                   OR (landed.payout_status = 'CLOSED_BUT_PAID' \
                                       AND landed.payout_id < payout.payout_id)))) \
               AS old_payout_claim_not_booked, \
             (SELECT count(*) FROM payout \
              WHERE (SELECT count(*) FROM payout_payment \
                     WHERE payout_payment.payout_id = payout.payout_id) <> 1) \
               AS old_payout_not_of_one_payment, \
             (SELECT count(*) FROM payout WHERE public_id IS NULL) AS old_payout_without_a_public_id, \
             count(*) FILTER (WHERE moved) AS payment_paid_out_not_settled, \
             count(*) FILTER (WHERE NOT moved) AS payment_not_paid_out",
            $more,
            " FROM (SELECT EXISTS (SELECT 1 FROM payout_payment tried \
                                   JOIN payout ON payout.payout_id = tried.payout_id \
                                   WHERE tried.payment_id = payment.payment_id \
                                     AND payout.payout_status = ANY($2)) AS moved \
                    FROM payment \
                    WHERE payment.payment_status = 'PAID' \
                      AND (payment.payout_owed IS NOT NULL OR payment.payout_started_at IS NOT NULL \
                           OR EXISTS (SELECT 1 FROM payout_payment tried \
                                      WHERE tried.payment_id = payment.payment_id) \
                           OR EXISTS (SELECT 1 FROM payout_preparation prepared \
                                      WHERE prepared.payment_id = payment.payment_id))",
            $of_the_batches,
            ") held"
        )
    };
}

macro_rules! not_of_the_batches {
    () => {
        " AND NOT EXISTS (SELECT 1 FROM payout_preparation started \
                          WHERE started.payment_id = payment.payment_id \
                            AND started.claimed_at IS NULL AND started.batch_source IS NOT NULL) \
          AND NOT EXISTS (SELECT 1 FROM payout_batch_payment linked \
                          WHERE linked.payment_id = payment.payment_id) \
          AND NOT EXISTS (SELECT 1 FROM old_payout_handover asked \
                          WHERE asked.payment_id = payment.payment_id \
                            AND asked.handed_over_at IS NULL)"
    };
}

macro_rules! handovers_not_ended {
    () => {
        ", (SELECT count(*) FROM old_payout_handover WHERE handed_over_at IS NULL) \
             AS old_payout_handover_not_ended"
    };
}

const LEFT_ON_THE_SCHEMA_OF_0_22_0: &str = left!("", "");
const LEFT_BESIDE_THE_BATCHES: &str = left!(not_of_the_batches!(), handovers_not_ended!());
const LEFT_BESIDE_WHAT_WAS_KEPT: &str = left!(
    not_of_the_batches!(),
    concat!(
        handovers_not_ended!(),
        ", (SELECT count(*) FROM payout \
            WHERE NOT EXISTS (SELECT 1 FROM old_payout kept \
                              WHERE kept.payout_id = payout.payout_id \
                                AND (kept.payout_status, kept.answered_at, kept.refusal_code, \
                                     kept.refusal_message, kept.acknowledged_at, \
                                     kept.closed_without_the_bank, kept.bank_answered_after_close_at, \
                                     kept.claim_booked_at) \
                                    IS NOT DISTINCT FROM \
                                    (payout.payout_status::text, payout.answered_at, payout.refusal_code, \
                                     payout.refusal_message, payout.acknowledged_at, \
                                     payout.closed_without_the_bank, payout.bank_answered_after_close_at, \
                                     payout.claim_booked_at))) \
             AS old_payout_changed_since_it_was_kept"
    )
);

fn statuses(of: impl Fn(PayoutStatus) -> bool) -> Vec<&'static str> {
    PayoutStatus::ALL
        .into_iter()
        .filter(|status| of(*status))
        .map(PayoutStatus::as_str)
        .collect()
}

pub async fn left_by_the_old_sender(pool: &PgPool) -> Result<OldSenderLeft, StoreFailed> {
    let mut read = pool.begin().await.map_err(failed)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *read)
        .await
        .map_err(failed)?;
    let (knows_the_batches, keeps_the_old_payouts): (bool, bool) = sqlx::query_as(SCHEMA)
        .fetch_one(&mut *read)
        .await
        .map_err(failed)?;
    let counted = sqlx::query(match (knows_the_batches, keeps_the_old_payouts) {
        (false, _) => LEFT_ON_THE_SCHEMA_OF_0_22_0,
        (true, false) => LEFT_BESIDE_THE_BATCHES,
        (true, true) => LEFT_BESIDE_WHAT_WAS_KEPT,
    })
    .bind(statuses(PayoutStatus::open))
    .bind(statuses(PayoutStatus::moved_money))
    .fetch_one(&mut *read)
    .await
    .map_err(failed)?;
    read.commit().await.map_err(failed)?;
    let mut left = Vec::new();
    for what in LeftByTheOldSender::ALL {
        let rows: Option<i64> = counted
            .try_get(what.column().as_str())
            .or_else(|unread| match unread {
                sqlx::Error::ColumnNotFound(_) => Ok(None),
                other => Err(other),
            })
            .map_err(failed)?;
        if let Some(rows) = rows.filter(|rows| *rows > 0) {
            left.push((what, rows));
        }
    }
    Ok(OldSenderLeft(left))
}
