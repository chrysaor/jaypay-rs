SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_attempt (
    payment_id bigint PRIMARY KEY CHECK (payment_id > 0),
    attempt_key text NOT NULL UNIQUE CHECK (attempt_key ~ '^[a-zA-Z0-9_-]{1,64}$'),
    merchant_id bigint NOT NULL CHECK (merchant_id > 0),
    account_id bigint NOT NULL REFERENCES registered_bank_account CHECK (account_id > 0),
    amount bigint NOT NULL CHECK (amount > 0),
    currency text NOT NULL CHECK (currency = 'KRW'),
    recorded_at timestamptz NOT NULL DEFAULT now()
);

CREATE FUNCTION payout_attempt_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of payout_attempt is neither changed nor deleted';
END;
$$;

CREATE TRIGGER payout_attempt_is_kept BEFORE UPDATE OR DELETE ON payout_attempt
    FOR EACH ROW EXECUTE FUNCTION payout_attempt_is_kept();
