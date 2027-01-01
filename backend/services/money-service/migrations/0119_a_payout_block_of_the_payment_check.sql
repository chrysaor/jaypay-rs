SET LOCAL lock_timeout = '5s';

ALTER TABLE public.payout_block
    DROP CONSTRAINT payout_block_cause_check,
    ADD CONSTRAINT payout_block_cause_check
        CHECK (cause IN ('STAFF', 'LEDGER', 'EVIDENCE_GAP', 'PAYMENT_CHECK')) NOT VALID;
