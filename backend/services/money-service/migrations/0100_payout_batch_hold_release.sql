SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_batch_hold_release (
    release_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    batch_id uuid NOT NULL REFERENCES payout_batch,
    approval_id bigint NOT NULL UNIQUE REFERENCES approval_request,
    request_key text NOT NULL CHECK (length(request_key) BETWEEN 1 AND 100),
    through_hold bigint NOT NULL CHECK (through_hold > 0),
    closed_as text NOT NULL CHECK (closed_as IN ('MOVED', 'REFUSED', 'CANCELLED')),
    returned boolean NOT NULL,
    asked_at timestamptz NOT NULL,
    CONSTRAINT payout_batch_hold_release_asked_once UNIQUE (batch_id, request_key),
    CONSTRAINT payout_batch_hold_release_returns_only_what_moved CHECK (NOT returned OR closed_as = 'MOVED')
);

CREATE INDEX payout_batch_hold_release_of_a_batch ON payout_batch_hold_release (batch_id, release_id);

ALTER TABLE payout_batch_evidence
    ADD COLUMN hold_number bigint,
    ADD COLUMN told_hold bigint,
    ADD COLUMN told_sent_back text,
    ADD COLUMN ended_by_release bigint REFERENCES payout_batch_hold_release;

UPDATE payout_batch_evidence held SET hold_number = numbered.hold_number
FROM (SELECT ctid, row_number() OVER (PARTITION BY batch_id ORDER BY recorded_at, ended_at NULLS LAST) AS hold_number
      FROM payout_batch_evidence WHERE kind = 'HOLD') numbered
WHERE held.ctid = numbered.ctid;

UPDATE payout_batch_evidence SET told_hold = 1, told_sent_back = 'BEYOND_THE_RETURN' WHERE told_kind = 'HOLD';

ALTER TABLE payout_batch_evidence
    DROP CONSTRAINT payout_batch_evidence_one_of_a_kind_at_once,
    DROP CONSTRAINT payout_batch_evidence_ends_only_a_hold_of_the_payouts,
    DROP CONSTRAINT payout_batch_evidence_ended_because_check,
    ADD CONSTRAINT payout_batch_evidence_ended_because_check
        CHECK (ended_because IN ('CHECKED_AGAIN', 'TAKEN_OVER_BY_THE_BANK', 'RELEASED')) NOT VALID,
    ADD CONSTRAINT payout_batch_evidence_ends_only_a_hold CHECK (ended_at IS NULL OR kind = 'HOLD') NOT VALID,
    ADD CONSTRAINT payout_batch_evidence_is_released_only_from_what_the_bank_said
        CHECK (ended_because IS NULL
            OR (ended_because = 'RELEASED') = (held_because IS DISTINCT FROM 'PAYOUTS_DO_NOT_MATCH')) NOT VALID,
    ADD CONSTRAINT payout_batch_evidence_names_the_release_that_ended_it
        CHECK ((ended_by_release IS NOT NULL) = coalesce(ended_because = 'RELEASED', false)) NOT VALID,
    ADD CONSTRAINT payout_batch_evidence_numbers_its_holds
        CHECK ((kind = 'HOLD') = (hold_number IS NOT NULL) AND hold_number > 0) NOT VALID,
    ADD CONSTRAINT payout_batch_evidence_names_the_hold_of_banking
        CHECK ((told_hold IS NOT NULL) = coalesce(told_kind = 'HOLD', false) AND told_hold > 0
            AND (told_sent_back IS NOT NULL) = (told_hold IS NOT NULL)
            AND told_sent_back IN ('NOTHING', 'AWAITS_RETURN', 'BEYOND_THE_RETURN')) NOT VALID;

CREATE UNIQUE INDEX payout_batch_evidence_one_of_a_kind ON payout_batch_evidence (batch_id, kind) WHERE kind <> 'HOLD';
CREATE UNIQUE INDEX payout_batch_evidence_hold_of_a_number ON payout_batch_evidence (batch_id, hold_number)
    WHERE kind = 'HOLD';
CREATE INDEX payout_batch_evidence_ended_by_release ON payout_batch_evidence (ended_by_release)
    WHERE ended_by_release IS NOT NULL;

GRANT SELECT, INSERT ON payout_batch_hold_release TO money_service;
GRANT UPDATE (ended_by_release) ON payout_batch_evidence TO money_service;
