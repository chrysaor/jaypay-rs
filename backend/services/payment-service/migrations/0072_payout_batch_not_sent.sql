SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch
    DROP CONSTRAINT payout_batch_outcome_check,
    ADD CONSTRAINT payout_batch_outcome_check
        CHECK (outcome IN ('MOVED', 'REFUSED', 'CANCELLED', 'NOT_SENT')) NOT VALID,
    ADD CONSTRAINT payout_batch_not_sent_without_a_number
        CHECK (outcome IS DISTINCT FROM 'NOT_SENT' OR transaction_number IS NULL) NOT VALID;
