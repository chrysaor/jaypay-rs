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
        CHECK (kind IN ('OPENED', 'OBSERVED', 'LIFTED', 'CLOSED'));

ALTER TABLE payout_control
    ADD COLUMN enforced_since timestamptz,
    ADD COLUMN evidence_max_age_seconds integer,
    ADD CONSTRAINT payout_control_enforced_with_an_age_of_its_evidence CHECK (
        (enforced_since IS NULL) = (evidence_max_age_seconds IS NULL)
        AND (evidence_max_age_seconds IS NULL OR evidence_max_age_seconds > 0)
    );

ALTER TABLE ledger_adjustment
    ADD COLUMN control_revision bigint;
