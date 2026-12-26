SET LOCAL lock_timeout = '5s';

ALTER TABLE top_up_ledger_pass
    VALIDATE CONSTRAINT top_up_ledger_pass_started_by_the_timer_or_staff,
    VALIDATE CONSTRAINT top_up_ledger_pass_staff_start_has_its_change;
