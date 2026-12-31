SET LOCAL lock_timeout = '5s';

GRANT SELECT (batch_id, merchant_id, amount, outcome, concluded_at, return_number)
    ON payout_batch TO clickhouse_payment;
