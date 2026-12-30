SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch
    VALIDATE CONSTRAINT payout_batch_outcome_check,
    VALIDATE CONSTRAINT payout_batch_not_sent_without_a_number;
