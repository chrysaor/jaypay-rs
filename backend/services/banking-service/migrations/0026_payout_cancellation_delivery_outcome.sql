SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_cancellation_delivery
    ADD COLUMN outcome text;

UPDATE payout_cancellation_delivery SET outcome = 'CANCELLED';

ALTER TABLE payout_cancellation_delivery
    ALTER COLUMN outcome SET NOT NULL,
    ADD CONSTRAINT payout_cancellation_delivery_outcome_check CHECK (outcome IN ('CANCELLED', 'REFUSED'));
