SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_preparation
    ADD COLUMN transaction_number bigint CHECK (transaction_number > 0),
    ADD COLUMN return_number bigint CHECK (return_number > 0 AND return_number <> transaction_number),
    ADD CHECK (transaction_number IS NULL OR claimed_at IS NOT NULL),
    ADD CHECK (return_number IS NULL OR transaction_number IS NOT NULL);

CREATE UNIQUE INDEX payout_preparation_movement ON payout_preparation (transaction_number)
    WHERE transaction_number IS NOT NULL;
CREATE UNIQUE INDEX payout_preparation_return ON payout_preparation (return_number)
    WHERE return_number IS NOT NULL;
