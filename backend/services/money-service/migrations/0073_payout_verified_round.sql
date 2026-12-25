SET LOCAL lock_timeout = '5s';

ALTER TABLE ledger_reconciliation_run
    ADD COLUMN payout_round_id bigint,
    ADD CONSTRAINT payout_round_follows_a_clean_pass CHECK (
        payout_round_id IS NULL OR (
            payout_round_id > 1 AND reason = 'SCHEDULED' AND outcome = 'COMPLETED'
            AND result IS NOT DISTINCT FROM 'PASS' AND scope IS NOT DISTINCT FROM 'CLEAN'
        )
    ) NOT VALID;

GRANT UPDATE (round_id) ON payout_budget_limit TO money_service;
