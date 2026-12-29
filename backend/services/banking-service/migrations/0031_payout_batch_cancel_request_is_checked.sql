SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_delivery VALIDATE CONSTRAINT payout_batch_delivery_held_for_a_known_cause;
ALTER TABLE payout_batch_delivery VALIDATE CONSTRAINT payout_batch_delivery_cancel_is_said_by_a_hold;
