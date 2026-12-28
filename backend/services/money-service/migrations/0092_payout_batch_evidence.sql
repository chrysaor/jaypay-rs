SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_batch_evidence (
    batch_id uuid NOT NULL REFERENCES payout_batch,
    kind text NOT NULL CHECK (kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION', 'RETURN', 'HOLD')),
    transaction_number bigint UNIQUE CHECK (transaction_number > 0),
    held_because text CHECK (held_because IN (
        'TOLD_BY_BANKING', 'ANOTHER_OUTCOME', 'NUMBER_OF_ANOTHER_EVIDENCE', 'PAYOUTS_DO_NOT_MATCH'
    )),
    told_kind text CHECK (told_kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION', 'RETURN', 'HOLD')),
    told_number bigint CHECK (told_number > 0),
    recorded_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (batch_id, kind),
    CONSTRAINT payout_batch_evidence_names_what_the_bank_booked
        CHECK ((kind = 'HOLD') = (transaction_number IS NULL)),
    CONSTRAINT payout_batch_evidence_holds_with_its_cause
        CHECK ((kind = 'HOLD') = (held_because IS NOT NULL) AND (kind = 'HOLD') = (told_kind IS NOT NULL)),
    CONSTRAINT payout_batch_evidence_names_what_contradicted
        CHECK ((told_number IS NOT NULL) = coalesce(told_kind <> 'HOLD', false))
);

CREATE UNIQUE INDEX payout_batch_evidence_one_outcome ON payout_batch_evidence (batch_id)
    WHERE kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION');

CREATE INDEX payout_batch_evidence_held ON payout_batch_evidence (batch_id) WHERE kind = 'HOLD';

ALTER TABLE payout_batch_wait DROP CONSTRAINT payout_batch_wait_reason_check;
ALTER TABLE payout_batch_wait ADD CONSTRAINT payout_batch_wait_reason_check CHECK (reason IN (
    'HELD_BY_EVIDENCE', 'OF_ANOTHER_INCARNATION', 'NEW_ACCOUNT_NEEDED', 'OWES_MORE', 'LIMIT_NOT_APPROVED',
    'OVER_THE_MAXIMUM'
));

GRANT SELECT, INSERT ON payout_batch_evidence TO money_service;
GRANT UPDATE (closed_at, closed_as, of_the_account) ON payout_batch TO money_service;
GRANT UPDATE (released_at) ON payout_batch_item TO money_service;
