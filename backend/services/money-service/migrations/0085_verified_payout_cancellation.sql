SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_cancellation
    ADD COLUMN verified_control_revision bigint,
    ADD CONSTRAINT positive_verified_control_revision CHECK (verified_control_revision > 0) NOT VALID;
