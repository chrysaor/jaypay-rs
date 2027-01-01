SET LOCAL lock_timeout = '5s';

ALTER TABLE payment ADD COLUMN close_acknowledged_at timestamptz;

UPDATE payment
   SET close_requested_at = asked.first_at
  FROM (SELECT started.payment_id, min(started.acted_at) AS first_at
          FROM review_action started
         WHERE started.action = 'CLOSE' AND started.outcome = 'STARTED'
           AND NOT EXISTS (SELECT FROM review_action retried
                            WHERE retried.payment_id = started.payment_id
                              AND retried.action = 'RETRY'
                              AND retried.action_id > started.action_id)
         GROUP BY started.payment_id) asked
 WHERE payment.payment_id = asked.payment_id
   AND payment.payment_status IN ('PAID', 'SETTLED')
   AND payment.close_requested_at IS NULL;
