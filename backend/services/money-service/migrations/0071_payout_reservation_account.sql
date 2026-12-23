SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_reservation
    ADD COLUMN account_id bigint,
    ADD CONSTRAINT payout_reservation_positive_account CHECK (account_id > 0) NOT VALID;
