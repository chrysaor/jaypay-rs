DO $$
BEGIN
    CREATE ROLE clickhouse_payment NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION;
EXCEPTION
    WHEN duplicate_object OR unique_violation THEN NULL;
END
$$;

GRANT SELECT (payment_id, franchise_id, request_price, fee, payout, refunded_amount, refunded_fee,
              payment_status, requested_at, approved_at, settled_at)
    ON payment TO clickhouse_payment;

GRANT SELECT (payout_id, merchant_id, amount, payout_status, requested_at, answered_at)
    ON payout TO clickhouse_payment;
