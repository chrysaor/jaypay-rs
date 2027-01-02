SET LOCAL lock_timeout = '5s';

ALTER TABLE public.ledger_reconciliation_run
    VALIDATE CONSTRAINT ledger_reconciliation_run_counts_what_it_read;

ALTER TABLE public.ledger_reconciliation_total
    VALIDATE CONSTRAINT ledger_reconciliation_total_kept_part_is_whole;
