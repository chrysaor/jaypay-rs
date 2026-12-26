SET LOCAL lock_timeout = '5s';

ALTER TABLE payment_ledger_pass
    VALIDATE CONSTRAINT payment_ledger_pass_started_by_the_timer_or_staff,
    VALIDATE CONSTRAINT payment_ledger_pass_staff_start_has_its_change;
