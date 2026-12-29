SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_obligation VALIDATE CONSTRAINT payout_obligation_has_an_order_only_for_a_batch;

DROP INDEX payout_obligation_for_a_batch;
