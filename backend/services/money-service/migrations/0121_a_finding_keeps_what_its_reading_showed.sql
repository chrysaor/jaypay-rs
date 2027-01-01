SET LOCAL lock_timeout = '5s';

ALTER TABLE public.ledger_reconciliation_finding
    ADD COLUMN shown jsonb;
