ALTER TABLE ledger_reconciliation_run
    ADD COLUMN revision_before_publication bigint,
    ADD COLUMN published_revision bigint,
    ADD COLUMN cutover_id uuid,
    ADD COLUMN source_digest text;

ALTER TABLE ledger_reconciliation_run
    ADD CONSTRAINT ledger_reconciliation_run_published_whole CHECK (
        (revision_before_publication IS NULL) = (published_revision IS NULL)
        AND (published_revision IS NULL OR outcome = 'COMPLETED')
        AND (published_revision IS NULL OR published_revision >= revision_before_publication)
    ) NOT VALID,
    ADD CONSTRAINT ledger_reconciliation_run_of_a_whole_cutover CHECK (
        (cutover_id IS NULL) = (source_digest IS NULL)
        AND (cutover_id IS NULL OR reason = 'ON_DEMAND')
    ) NOT VALID;

ALTER TABLE payout_control_command
    ADD COLUMN source jsonb,
    DROP CONSTRAINT payout_control_command_operation_check,
    ADD CONSTRAINT payout_control_command_operation_check
        CHECK (operation IN ('STOP', 'LIFT', 'LEDGER_LIFT', 'IMPORT')) NOT VALID,
    DROP CONSTRAINT payout_control_command_outcome_check,
    ADD CONSTRAINT payout_control_command_outcome_check
        CHECK (outcome IN (
            'OPENED', 'OBSERVED', 'LIFTED', 'STALE_EVIDENCE', 'BLOCK_NOT_OPEN', 'BLOCK_NOT_OF_STAFF',
            'BLOCK_NOT_FOUND', 'REQUESTED', 'MISMATCH_FOUND', 'NOT_PROOF', 'ALGORITHM_NOT_SUPPORTED',
            'NOT_READ', 'BLOCK_NOT_OF_LEDGER', 'HELD_FOR_THE_HANDOVER'
        )) NOT VALID,
    ADD CONSTRAINT payout_control_command_source_only_of_an_import
        CHECK ((source IS NOT NULL) = (operation = 'IMPORT')) NOT VALID;

CREATE TABLE payout_control_activation (
    the_only_row boolean PRIMARY KEY DEFAULT true CHECK (the_only_row),
    activation_key text NOT NULL CHECK (activation_key <> '' AND char_length(activation_key) <= 128),
    cutover_id uuid NOT NULL,
    source_digest text NOT NULL CHECK (source_digest <> '' AND char_length(source_digest) <= 128),
    environment text NOT NULL CHECK (environment <> '' AND char_length(environment) <= 64),
    incarnation uuid NOT NULL,
    activation_revision bigint NOT NULL CHECK (activation_revision > 0),
    run_id bigint NOT NULL REFERENCES ledger_reconciliation_run,
    evidence_max_age_seconds integer NOT NULL CHECK (evidence_max_age_seconds > 0),
    staff text NOT NULL,
    reason_code text NOT NULL,
    reason text,
    reference text,
    covered jsonb NOT NULL,
    preflight jsonb NOT NULL,
    activated_at timestamptz NOT NULL
);
