SET LOCAL lock_timeout = '5s';

DO $$
DECLARE
    asked bigint;
BEGIN
    FOR asked IN
        SELECT payment.payment_id
          FROM payment
         WHERE payment.payment_id IN (SELECT started.payment_id
                                        FROM review_action started
                                       WHERE started.action = 'CLOSE' AND started.outcome = 'STARTED')
           AND payment.payment_status IN ('REQUESTED', 'PAID', 'SETTLED')
           AND payment.close_requested_at IS NULL
         ORDER BY payment.payment_id
    LOOP
        PERFORM FROM payment WHERE payment_id = asked FOR NO KEY UPDATE;
        UPDATE payment
           SET close_requested_at = (SELECT min(started.acted_at)
                                       FROM review_action started
                                      WHERE started.payment_id = asked
                                        AND started.action = 'CLOSE' AND started.outcome = 'STARTED'
                                        AND NOT EXISTS (SELECT FROM review_action retried
                                                         WHERE retried.payment_id = asked
                                                           AND retried.action = 'RETRY'
                                                           AND retried.action_id > started.action_id))
         WHERE payment_id = asked
           AND payment_status IN ('REQUESTED', 'PAID', 'SETTLED')
           AND close_requested_at IS NULL;
    END LOOP;
END;
$$;
