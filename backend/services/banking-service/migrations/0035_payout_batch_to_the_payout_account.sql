SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_designation
    ADD CONSTRAINT payout_designation_of_an_account UNIQUE (merchant_id, revision, account_id);

ALTER TABLE payout_batch_attempt
    DROP CONSTRAINT payout_batch_attempt_account_id_fkey,
    ADD COLUMN designation_revision bigint NOT NULL,
    ADD COLUMN payout_day date NOT NULL,
    ADD CONSTRAINT payout_batch_attempt_to_a_designated_account
        FOREIGN KEY (merchant_id, designation_revision, account_id)
        REFERENCES payout_designation (merchant_id, revision, account_id);
