SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_wait
    ADD COLUMN account_id bigint CHECK (account_id > 0);
