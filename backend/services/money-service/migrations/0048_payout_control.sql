CREATE TABLE payout_control (
    the_only_row boolean PRIMARY KEY DEFAULT true CHECK (the_only_row),
    incarnation uuid NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    changed_at timestamptz NOT NULL
);

INSERT INTO payout_control (incarnation, revision, changed_at)
VALUES (gen_random_uuid(), 1, now());

CREATE TABLE payout_block (
    block_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    scope text NOT NULL CHECK (scope IN ('GLOBAL', 'MERCHANT')),
    merchant_id text,
    cause text NOT NULL CHECK (cause IN ('STAFF', 'LEDGER', 'EVIDENCE_GAP')),
    opened_incarnation uuid NOT NULL,
    opened_at timestamptz NOT NULL,
    opened_revision bigint NOT NULL CHECK (opened_revision > 0),
    last_observed_incarnation uuid NOT NULL,
    last_observed_revision bigint NOT NULL,
    closed_incarnation uuid,
    closed_at timestamptz,
    closed_revision bigint,
    CHECK ((scope = 'MERCHANT') = (merchant_id IS NOT NULL)),
    CHECK (
        (closed_at IS NULL) = (closed_revision IS NULL)
        AND (closed_at IS NULL) = (closed_incarnation IS NULL)
    ),
    CHECK (
        last_observed_incarnation <> opened_incarnation
        OR last_observed_revision >= opened_revision
    ),
    CHECK (
        closed_incarnation IS NULL
        OR closed_incarnation <> last_observed_incarnation
        OR closed_revision > last_observed_revision
    )
);

CREATE UNIQUE INDEX payout_block_one_open_for_each_cause
    ON payout_block (scope, COALESCE(merchant_id, ''), cause)
    WHERE closed_at IS NULL;

CREATE TABLE payout_control_command (
    command_key text PRIMARY KEY CHECK (command_key <> '' AND char_length(command_key) <= 128),
    operation text NOT NULL CHECK (operation IN ('STOP', 'LIFT')),
    fingerprint text NOT NULL,
    staff text NOT NULL,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    block_id bigint REFERENCES payout_block,
    outcome text NOT NULL
        CHECK (outcome IN ('OPENED', 'OBSERVED', 'LIFTED', 'STALE_EVIDENCE', 'BLOCK_NOT_OPEN', 'BLOCK_NOT_OF_STAFF', 'BLOCK_NOT_FOUND')),
    incarnation uuid NOT NULL,
    revision bigint NOT NULL,
    answered_at timestamptz NOT NULL,
    CHECK ((outcome = 'BLOCK_NOT_FOUND') = (block_id IS NULL))
);

CREATE TABLE payout_block_event (
    event_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    block_id bigint NOT NULL REFERENCES payout_block,
    kind text NOT NULL CHECK (kind IN ('OPENED', 'OBSERVED', 'LIFTED')),
    incarnation uuid NOT NULL,
    revision bigint NOT NULL,
    command_key text REFERENCES payout_control_command,
    run_id bigint REFERENCES ledger_reconciliation_run,
    occurred_at timestamptz NOT NULL,
    CHECK (num_nonnulls(command_key, run_id) = 1)
);

CREATE INDEX payout_block_event_of_a_block ON payout_block_event (block_id, event_id);
