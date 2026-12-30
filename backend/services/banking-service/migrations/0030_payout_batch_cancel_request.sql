SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_batch_cancel_request (
    cancel_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    batch_id uuid NOT NULL REFERENCES payout_batch_attempt,
    staff text NOT NULL CHECK (length(btrim(staff)) BETWEEN 1 AND 200),
    reason_code text NOT NULL CHECK (reason_code IN (
        'SYSTEM_FAULT', 'CONFIRMED_WITH_THE_OTHER_SIDE', 'CUSTOMER_REQUEST', 'OTHER'
    )),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 1000),
    reference text CHECK (length(reference) BETWEEN 1 AND 200),
    answer text NOT NULL CHECK (answer IN (
        'NO_ANSWER', 'NEVER_RECEIVED', 'CANCELLED', 'LANDED', 'STILL_PROCESSING',
        'REFUSED', 'REFUSED_BUT_MOVED'
    )),
    cancelled_number bigint CHECK (cancelled_number > 0),
    asked_at timestamptz NOT NULL,
    CONSTRAINT payout_batch_cancel_request_confirmed_by_an_answer
        CHECK (cancelled_number IS NULL OR answer IN ('CANCELLED', 'REFUSED'))
);

CREATE INDEX payout_batch_cancel_request_of_a_batch ON payout_batch_cancel_request (batch_id, cancel_id);

ALTER TABLE payout_batch_delivery
    ADD COLUMN cancelled_number bigint,
    DROP CONSTRAINT payout_batch_delivery_held_for_a_known_cause,
    ADD CONSTRAINT payout_batch_delivery_held_for_a_known_cause
        CHECK (held_because IN (
            'NOT_RECORDED', 'BANK_ANSWER', 'NO_LONGER_PROVEN', 'REFUSED_BY_THE_LEDGER',
            'RETURN_NOT_PROVEN', 'BOOKING_CORRECTED', 'CANCEL_ASKED'
        )) NOT VALID,
    ADD CONSTRAINT payout_batch_delivery_cancel_is_said_by_a_hold
        CHECK (cancelled_number IS NULL OR (kind = 'HOLD' AND cancelled_number > 0)) NOT VALID;
