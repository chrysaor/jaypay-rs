SET LOCAL lock_timeout = '5s';

ALTER TABLE bank_balance_checkpoint
    ADD COLUMN row_lock_permit boolean
        CONSTRAINT bank_balance_checkpoint_row_lock_permit_is_never_set CHECK (row_lock_permit IS NULL);
