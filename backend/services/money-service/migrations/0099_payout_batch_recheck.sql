SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_batch_recheck (
    recheck_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    batch_id uuid NOT NULL REFERENCES payout_batch_draft,
    kind text NOT NULL CHECK (kind IN ('DRAFT', 'CONFIRMATION', 'REVERSAL', 'RELEASE')),
    request_key text NOT NULL CHECK (length(request_key) BETWEEN 1 AND 100),
    staff text NOT NULL CHECK (length(staff) BETWEEN 1 AND 200),
    reason_code text NOT NULL CHECK (length(reason_code) BETWEEN 1 AND 64),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 1000),
    reference text CHECK (length(reference) BETWEEN 1 AND 200),
    asked_at timestamptz NOT NULL,
    stopped_at timestamptz NOT NULL,
    stopped_because text NOT NULL CHECK (stopped_because IN ('PAYMENT_DIFFERS', 'TOTAL_DIFFERS')),
    stopped_at_payment bigint CHECK (stopped_at_payment > 0),
    payments bigint NOT NULL CHECK (payments >= 0),
    amount bigint NOT NULL CHECK (amount >= 0),
    CONSTRAINT payout_batch_recheck_asked_once UNIQUE (batch_id, request_key),
    CONSTRAINT payout_batch_recheck_names_the_payment_that_differs
        CHECK ((stopped_at_payment IS NOT NULL) = (stopped_because = 'PAYMENT_DIFFERS'))
);

CREATE INDEX payout_batch_recheck_of_a_batch ON payout_batch_recheck (batch_id, recheck_id);

ALTER TABLE payout_batch_evidence
    ADD COLUMN ended_at timestamptz,
    ADD COLUMN ended_because text CHECK (ended_because IN ('CHECKED_AGAIN', 'TAKEN_OVER_BY_THE_BANK')),
    ADD COLUMN ended_by_recheck bigint UNIQUE REFERENCES payout_batch_recheck,
    ADD CONSTRAINT payout_batch_evidence_ends_only_a_hold_of_the_payouts
        CHECK (ended_at IS NULL OR held_because IS NOT DISTINCT FROM 'PAYOUTS_DO_NOT_MATCH'),
    ADD CONSTRAINT payout_batch_evidence_ends_with_its_cause CHECK ((ended_at IS NULL) = (ended_because IS NULL)),
    ADD CONSTRAINT payout_batch_evidence_names_the_recheck_that_ended_it
        CHECK ((ended_by_recheck IS NOT NULL) = coalesce(ended_because = 'CHECKED_AGAIN', false)),
    DROP CONSTRAINT payout_batch_evidence_pkey,
    ADD CONSTRAINT payout_batch_evidence_one_of_a_kind_at_once UNIQUE NULLS NOT DISTINCT (batch_id, kind, ended_at);

DROP INDEX payout_batch_evidence_held;
CREATE INDEX payout_batch_evidence_held ON payout_batch_evidence (batch_id) WHERE kind = 'HOLD' AND ended_at IS NULL;

GRANT SELECT, INSERT ON payout_batch_recheck TO money_service;
GRANT UPDATE (ended_at, ended_because, ended_by_recheck) ON payout_batch_evidence TO money_service;
