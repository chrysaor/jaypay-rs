SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_control
    ADD COLUMN deciding_run_id bigint,
    ADD COLUMN deciding_incarnation uuid,
    ADD COLUMN deciding_revision bigint,
    ADD CONSTRAINT payout_deciding_run FOREIGN KEY (deciding_run_id)
        REFERENCES ledger_reconciliation_run (run_id) NOT VALID,
    ADD CONSTRAINT payout_deciding_owner CHECK (
        (deciding_run_id IS NULL AND deciding_incarnation IS NULL AND deciding_revision IS NULL)
        OR (deciding_run_id IS NOT NULL AND deciding_incarnation IS NOT NULL
            AND deciding_revision IS NOT NULL AND deciding_revision > 0 AND enforced_since IS NOT NULL)
    ) NOT VALID;
