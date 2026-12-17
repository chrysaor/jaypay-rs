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
