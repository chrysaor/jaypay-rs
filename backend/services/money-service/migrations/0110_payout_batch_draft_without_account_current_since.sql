SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_draft DROP COLUMN account_current_since;
