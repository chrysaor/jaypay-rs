SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_evidence
    ADD COLUMN told_cancelled_number bigint,
    ADD CONSTRAINT payout_batch_evidence_cancel_is_told_by_a_hold_of_banking
        CHECK (told_cancelled_number IS NULL OR (told_hold IS NOT NULL AND told_cancelled_number > 0)) NOT VALID;

ALTER TABLE payout_batch_hold_release
    ADD COLUMN closes_as text,
    ALTER COLUMN closed_as DROP NOT NULL,
    ADD CONSTRAINT payout_batch_hold_release_closes_only_as_cancelled
        CHECK (closes_as = 'CANCELLED') NOT VALID,
    ADD CONSTRAINT payout_batch_hold_release_closes_what_is_open
        CHECK ((closed_as IS NULL) = (closes_as IS NOT NULL)) NOT VALID;
