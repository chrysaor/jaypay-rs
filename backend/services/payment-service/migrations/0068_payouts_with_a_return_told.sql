SET LOCAL lock_timeout = '5s';

CREATE INDEX payout_preparation_with_a_return_told ON payout_preparation (payment_id)
    WHERE claimed_at IS NOT NULL AND return_number IS NULL AND return_told_at IS NOT NULL;
