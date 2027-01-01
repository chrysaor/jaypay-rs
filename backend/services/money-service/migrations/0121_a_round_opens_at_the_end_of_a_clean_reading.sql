SET LOCAL lock_timeout = '5s';

UPDATE public.payout_control
SET deciding_run_id = NULL, deciding_incarnation = NULL, deciding_revision = NULL
WHERE deciding_run_id IS NOT NULL;

ALTER TABLE public.ledger_reconciliation_run
    ADD COLUMN payout_round_carried bigint,
    DROP CONSTRAINT payout_round_follows_a_clean_pass,
    ADD CONSTRAINT payout_round_follows_a_clean_pass CHECK (
        payout_round_id IS NULL OR (
            payout_round_id > 1 AND outcome = 'COMPLETED'
            AND result IS NOT DISTINCT FROM 'PASS' AND scope IS NOT DISTINCT FROM 'CLEAN'
        )
    ) NOT VALID,
    ADD CONSTRAINT payout_round_carried_is_of_a_round CHECK (
        payout_round_carried IS NULL OR (payout_round_carried >= 0 AND payout_round_id IS NOT NULL)
    ) NOT VALID;
