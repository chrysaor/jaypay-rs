use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use crate::domain::{CURRENCY, payout_batch::BatchStep};

#[derive(FromRow)]
pub(in crate::adapter) struct StepOfABatch {
    pub batch_id: Uuid,
    pub transaction_number: Option<i64>,
    pub entry_keys: Vec<String>,
}

pub(in crate::adapter) async fn step_that_posted(
    db: &mut PgConnection,
    step: BatchStep,
    payout_key: &str,
) -> Result<Option<StepOfABatch>, sqlx::Error> {
    sqlx::query_as(
        "SELECT i.batch_id, \
           (SELECT transaction_number FROM payout_batch_evidence \
            WHERE batch_id = i.batch_id AND kind = $2) AS transaction_number, \
           array_agg($3 || o.entry_key) AS entry_keys \
         FROM payout_batch_item i JOIN payout_obligation o USING (payment_id) \
         WHERE i.released_at IS NULL AND i.batch_id = ( \
           SELECT own.batch_id FROM payout_obligation asked JOIN payout_batch_item own USING (payment_id) \
           WHERE asked.entry_key = $1 AND own.released_at IS NULL) \
         GROUP BY i.batch_id",
    )
    .bind(payout_key)
    .bind(step.evidence())
    .bind(step.prefix())
    .fetch_optional(db)
    .await
}

pub(in crate::adapter) struct LineOfTheBank<'a> {
    pub request: &'a str,
    pub transaction_number: i64,
    pub amount: i64,
}

pub(in crate::adapter) async fn agrees_with_the_bank(
    db: &mut PgConnection,
    batch_id: Uuid,
    step: BatchStep,
    line: &LineOfTheBank<'_>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM payout_batch b JOIN payout_batch_reservation r USING (batch_id) \
           JOIN payout_batch_evidence e ON e.batch_id = b.batch_id AND e.kind = $2 \
           WHERE b.batch_id = $1 AND b.closed_as = 'MOVED' AND b.currency = $7 AND r.amount = b.amount \
             AND e.transaction_number = $5 AND b.amount = $4::bigint * $6 \
             AND ($2 <> 'MOVEMENT' OR r.attempt_key = $8) \
             AND NOT EXISTS (SELECT 1 FROM payout_batch_evidence held \
                             WHERE held.batch_id = b.batch_id AND held.kind = 'HOLD') \
             AND (b.payments, b.amount) = ( \
               SELECT count(*), sum(i.sent) \
               FROM payout_batch_item i JOIN payout_obligation o USING (payment_id) \
               CROSS JOIN LATERAL ( \
                 SELECT count(*) AS lines, \
                   count(*) FILTER (WHERE line.account_type = 'BANK' AND line.account_owner = '' \
                     AND line.currency = b.currency AND line.amount = $4 * i.sent) AS of_the_bank, \
                   count(*) FILTER (WHERE line.account_type = 'BANK_TRANSFER_CLEARING' \
                     AND line.account_owner = o.entry_key AND line.currency = b.currency AND line.amount = -$4 * i.sent) AS of_the_clearing \
                 FROM ledger_line line \
                 WHERE line.entry_key = $3 || o.entry_key) posted \
               WHERE i.batch_id = b.batch_id AND i.released_at IS NULL AND i.sent = o.sent \
                 AND o.merchant_id = b.merchant_id AND o.currency = b.currency AND o.provenance = 'LIVE' \
                 AND o.control_incarnation = r.incarnation \
                 AND o.control_revision BETWEEN 1 AND r.control_revision \
                 AND posted.lines = 2 AND posted.of_the_bank = 1 AND posted.of_the_clearing = 1 \
                 AND ($2 <> 'MOVEMENT' OR EXISTS (SELECT 1 FROM ledger_command c \
                   WHERE c.scope = 'PAYOUT_CONFIRMATION' AND c.business_id = i.payment_id::text \
                     AND c.operation = 'PAYOUT_CONFIRMATION' AND c.caller = 'banking-service' \
                     AND c.result = 'CONFIRMED' AND c.entry_keys = ARRAY[$3 || o.entry_key]::text[]))))",
    )
    .bind(batch_id)
    .bind(step.evidence())
    .bind(step.prefix())
    .bind(step.direction())
    .bind(line.transaction_number)
    .bind(line.amount)
    .bind(CURRENCY)
    .bind(line.request)
    .fetch_one(db)
    .await
}
