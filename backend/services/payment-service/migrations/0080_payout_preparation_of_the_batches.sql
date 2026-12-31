SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_preparation
    ADD COLUMN batch_source text CHECK (batch_source IN ('QUOTE', 'RAISE', 'HANDOVER'));

UPDATE payment
   SET payout_started_at = tried.first_requested_at
  FROM (SELECT payout_payment.payment_id, min(payout.requested_at) AS first_requested_at
          FROM payout_payment JOIN payout ON payout.payout_id = payout_payment.payout_id
         GROUP BY payout_payment.payment_id) tried
 WHERE payment.payment_id = tried.payment_id
   AND payment.payout_owed IS NULL
   AND payment.payout_started_at IS NULL;

UPDATE payout_preparation
   SET batch_source = CASE
           WHEN handover.payment_id IS NULL THEN 'QUOTE'
           WHEN cardinality(handover.attempts) = 0 THEN 'RAISE'
           ELSE 'HANDOVER'
       END
  FROM payment
  LEFT JOIN old_payout_handover handover ON handover.payment_id = payment.payment_id
 WHERE payment.payment_id = payout_preparation.payment_id
   AND payout_preparation.claimed_at IS NULL
   AND (handover.handed_over_at IS NOT NULL
        OR (handover.payment_id IS NULL
            AND NOT EXISTS (SELECT 1 FROM payout_payment tried
                             WHERE tried.payment_id = payment.payment_id)));
