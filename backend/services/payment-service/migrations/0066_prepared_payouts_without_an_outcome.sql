SET LOCAL lock_timeout = '5s';

CREATE INDEX payout_preparation_without_an_outcome ON payout_preparation (payment_id)
    WHERE claimed_at IS NOT NULL AND transaction_number IS NULL;
