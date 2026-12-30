SET LOCAL lock_timeout = '5s';

INSERT INTO payout_batch_input (payment_id, merchant_id, batch_order)
SELECT payment_id, merchant_id, batch_order FROM payout_obligation WHERE for_batch;
