SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch
    DROP CONSTRAINT payout_batch_closed_as_check,
    ADD CONSTRAINT payout_batch_closed_as_check
        CHECK (closed_as IN ('MOVED', 'REFUSED', 'CANCELLED', 'NOT_SENT')) NOT VALID;

ALTER TABLE payout_batch_evidence
    DROP CONSTRAINT payout_batch_evidence_kind_check,
    DROP CONSTRAINT payout_batch_evidence_told_kind_check,
    DROP CONSTRAINT payout_batch_evidence_names_what_the_bank_booked,
    DROP CONSTRAINT payout_batch_evidence_names_what_contradicted,
    ADD CONSTRAINT payout_batch_evidence_kind_check
        CHECK (kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION', 'NOT_SENT', 'RETURN', 'HOLD')) NOT VALID,
    ADD CONSTRAINT payout_batch_evidence_told_kind_check
        CHECK (told_kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION', 'NOT_SENT', 'RETURN', 'HOLD')) NOT VALID,
    ADD CONSTRAINT payout_batch_evidence_names_what_the_bank_booked
        CHECK ((kind IN ('NOT_SENT', 'HOLD')) = (transaction_number IS NULL)) NOT VALID,
    ADD CONSTRAINT payout_batch_evidence_names_what_contradicted
        CHECK ((told_number IS NOT NULL) = coalesce(told_kind NOT IN ('NOT_SENT', 'HOLD'), false)) NOT VALID;

ALTER TABLE payout_batch_hold_release
    DROP CONSTRAINT payout_batch_hold_release_closed_as_check,
    ADD CONSTRAINT payout_batch_hold_release_closed_as_check
        CHECK (closed_as IN ('MOVED', 'REFUSED', 'CANCELLED', 'NOT_SENT')) NOT VALID;

DROP INDEX payout_batch_evidence_one_outcome;
CREATE UNIQUE INDEX payout_batch_evidence_one_outcome ON payout_batch_evidence (batch_id)
    WHERE kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION', 'NOT_SENT');
