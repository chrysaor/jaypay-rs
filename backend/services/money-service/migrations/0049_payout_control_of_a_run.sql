ALTER TABLE ledger_reconciliation_run
    ADD COLUMN observed_incarnation uuid,
    ADD COLUMN observed_revision bigint;

ALTER TABLE ledger_reconciliation_run
    ADD CONSTRAINT ledger_reconciliation_run_observed_the_whole_control CHECK (
        (observed_incarnation IS NULL) = (observed_revision IS NULL)
    ) NOT VALID,
    ADD CONSTRAINT ledger_reconciliation_run_observed_only_when_completed CHECK (
        outcome = 'COMPLETED' OR observed_incarnation IS NULL
    ) NOT VALID;

ALTER TABLE payout_block_event
    DROP CONSTRAINT payout_block_event_kind_check,
    ADD CONSTRAINT payout_block_event_kind_check
        CHECK (kind IN ('OPENED', 'OBSERVED', 'LIFTED', 'CLOSED')) NOT VALID;

ALTER TABLE payout_control
    ADD COLUMN enforced_since timestamptz,
    ADD COLUMN evidence_max_age_seconds integer,
    ADD CONSTRAINT payout_control_enforced_with_an_age_of_its_evidence CHECK (
        (enforced_since IS NULL) = (evidence_max_age_seconds IS NULL)
        AND (evidence_max_age_seconds IS NULL OR evidence_max_age_seconds > 0)
    );

ALTER TABLE ledger_adjustment
    ADD COLUMN control_revision bigint;

ALTER TABLE payout_control
    ADD COLUMN algorithm_version integer;

UPDATE payout_control SET algorithm_version = 3;

ALTER TABLE payout_control
    ALTER COLUMN algorithm_version SET NOT NULL,
    ADD CONSTRAINT payout_control_algorithm_version_check CHECK (algorithm_version > 0);

ALTER TABLE payout_control_command
    ADD COLUMN run_id bigint REFERENCES ledger_reconciliation_run,
    DROP CONSTRAINT payout_control_command_operation_check,
    ADD CONSTRAINT payout_control_command_operation_check
        CHECK (operation IN ('STOP', 'LIFT', 'LEDGER_LIFT')) NOT VALID,
    DROP CONSTRAINT payout_control_command_outcome_check,
    ADD CONSTRAINT payout_control_command_outcome_check
        CHECK (outcome IN (
            'OPENED', 'OBSERVED', 'LIFTED', 'STALE_EVIDENCE', 'BLOCK_NOT_OPEN', 'BLOCK_NOT_OF_STAFF',
            'BLOCK_NOT_FOUND', 'REQUESTED', 'MISMATCH_FOUND', 'NOT_PROOF', 'ALGORITHM_NOT_SUPPORTED',
            'NOT_READ', 'BLOCK_NOT_OF_LEDGER'
        )) NOT VALID,
    ADD CONSTRAINT payout_control_command_run_only_of_a_ledger_lift
        CHECK (run_id IS NULL OR operation = 'LEDGER_LIFT') NOT VALID;
