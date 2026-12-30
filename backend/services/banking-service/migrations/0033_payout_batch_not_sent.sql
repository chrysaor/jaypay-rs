SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_delivery
    DROP CONSTRAINT payout_batch_delivery_kind_check,
    DROP CONSTRAINT payout_batch_delivery_names_what_the_bank_booked,
    ADD CONSTRAINT payout_batch_delivery_kind_check
        CHECK (kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION', 'NOT_SENT', 'RETURN', 'HOLD')) NOT VALID,
    ADD CONSTRAINT payout_batch_delivery_names_what_the_bank_booked
        CHECK ((kind IN ('NOT_SENT', 'HOLD')) = (transaction_number IS NULL)) NOT VALID;

DROP INDEX payout_batch_delivery_one_outcome;
CREATE UNIQUE INDEX payout_batch_delivery_one_outcome ON payout_batch_delivery (batch_id)
    WHERE kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION', 'NOT_SENT');

DROP INDEX payout_batch_delivery_closed;
CREATE INDEX payout_batch_delivery_closed ON payout_batch_delivery (due_at, batch_id)
    WHERE acknowledged_at IS NOT NULL AND kind IN ('REFUSAL', 'CANCELLATION', 'NOT_SENT');
