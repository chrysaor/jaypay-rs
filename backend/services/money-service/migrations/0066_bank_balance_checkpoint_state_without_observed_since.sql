SET LOCAL lock_timeout = '5s';

ALTER TABLE bank_balance_checkpoint_state DROP COLUMN observed_since;
