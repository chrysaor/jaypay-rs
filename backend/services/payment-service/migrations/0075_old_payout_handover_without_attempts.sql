SET LOCAL lock_timeout = '5s';

ALTER TABLE old_payout_handover
    DROP CONSTRAINT old_payout_handover_attempts_check,
    ADD CONSTRAINT old_payout_handover_attempts_check CHECK (cardinality(attempts) <= 100);
