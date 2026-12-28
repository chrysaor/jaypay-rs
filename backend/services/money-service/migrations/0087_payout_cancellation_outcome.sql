SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_cancellation
    ADD COLUMN outcome text;

UPDATE payout_cancellation SET outcome = 'CANCELLED';

ALTER TABLE payout_cancellation
    ALTER COLUMN outcome SET NOT NULL,
    ADD CONSTRAINT payout_cancellation_outcome_check CHECK (outcome IN ('CANCELLED', 'REFUSED'));
