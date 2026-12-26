WITH refunds AS (
    SELECT merchant_id,
           sum(merchant_share) FILTER (WHERE after_payout AND refund_status = 'SUCCEEDED') AS shares,
           count(*) FILTER (WHERE refund_status NOT IN ('SUCCEEDED', 'REFUSED')) AS unresolved
    FROM refund
    GROUP BY merchant_id
), attempts AS (
    SELECT franchise_id, payment_status, payout_owed, payout_posted_at, payout_offset,
           payout, refunded_amount, refunded_fee,
           payout_started_at IS NOT NULL OR payout_posted_at IS NOT NULL
           OR EXISTS (SELECT 1 FROM payout_payment WHERE payout_payment.payment_id = payment.payment_id)
               AS started
    FROM payment
), payments AS (
    SELECT franchise_id AS merchant_id,
           sum(payout_offset) FILTER (WHERE payout_posted_at IS NOT NULL) AS offsets,
           sum(greatest(payout - refunded_amount + refunded_fee, 0))
               FILTER (WHERE payment_status = 'PAID' AND payout_owed IS NULL
                       AND NOT started) AS unstarted,
           count(*) FILTER (WHERE payment_status = 'REQUESTED'
                            OR (payout_owed IS NOT NULL AND payout_posted_at IS NULL)
                            OR (payout_owed IS NULL AND (started OR payment_status = 'SETTLED'))
                            OR (payout_owed IS NOT NULL AND payout_offset IS NULL)) AS unresolved
    FROM attempts
    GROUP BY franchise_id
)
SELECT merchant_id::text AS merchant_id,
       coalesce(shares, 0)::bigint AS refund_shares,
       coalesce(offsets, 0)::bigint AS posted_offsets,
       coalesce(unstarted, 0)::bigint AS unstarted_payouts,
       coalesce(refunds.unresolved, 0) + coalesce(payments.unresolved, 0) AS unresolved
FROM refunds FULL JOIN payments USING (merchant_id)
WHERE shares > 0 OR offsets > 0 OR refunds.unresolved > 0 OR payments.unresolved > 0
ORDER BY merchant_id;
