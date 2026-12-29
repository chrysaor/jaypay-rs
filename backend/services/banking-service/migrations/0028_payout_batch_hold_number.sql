SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_delivery
    ADD COLUMN hold_number bigint NOT NULL DEFAULT 0,
    ADD COLUMN held_because text,
    ADD COLUMN held_on text;

UPDATE payout_batch_delivery
SET hold_number = 1, held_because = 'NOT_RECORDED', held_on = ''
WHERE kind = 'HOLD';

CREATE UNIQUE INDEX payout_batch_delivery_one_of_a_number
    ON payout_batch_delivery (batch_id, kind, hold_number);

ALTER TABLE payout_batch_delivery
    DROP CONSTRAINT payout_batch_delivery_pkey,
    ADD CONSTRAINT payout_batch_delivery_pkey PRIMARY KEY USING INDEX payout_batch_delivery_one_of_a_number;

ALTER TABLE payout_batch_delivery
    ADD CONSTRAINT payout_batch_delivery_numbers_its_holds
        CHECK (hold_number >= 0 AND (kind = 'HOLD') = (hold_number > 0)) NOT VALID,
    ADD CONSTRAINT payout_batch_delivery_says_why_it_holds
        CHECK ((kind = 'HOLD') = (held_because IS NOT NULL) AND (kind = 'HOLD') = (held_on IS NOT NULL)) NOT VALID,
    ADD CONSTRAINT payout_batch_delivery_held_for_a_known_cause
        CHECK (held_because IN (
            'NOT_RECORDED', 'BANK_ANSWER', 'NO_LONGER_PROVEN', 'REFUSED_BY_THE_LEDGER',
            'RETURN_NOT_PROVEN', 'BOOKING_CORRECTED'
        )) NOT VALID;
