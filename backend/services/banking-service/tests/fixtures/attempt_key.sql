SET LOCAL lock_timeout = '5s';
LOCK TABLE payout_attempt, bank_transfer IN SHARE ROW EXCLUSIVE MODE;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM payout_attempt p JOIN bank_transfer t ON t.request_id = p.attempt_key
    ) THEN
        RAISE EXCEPTION 'A payout and a transfer already share a request' USING ERRCODE = 'JP731';
    END IF;
END;
$$;

CREATE TABLE payout_attempt_key (
    request_id text PRIMARY KEY
);

INSERT INTO payout_attempt_key (request_id) SELECT attempt_key FROM payout_attempt;

CREATE FUNCTION claim_attempt_key() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    claimed text;
BEGIN
    IF TG_TABLE_NAME = 'payout_attempt' THEN
        claimed := NEW.attempt_key;
        IF EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = claimed) THEN
            RAISE EXCEPTION 'A transfer already uses the request' USING ERRCODE = 'JP731';
        END IF;
    ELSE
        claimed := NEW.request_id;
    END IF;

    INSERT INTO payout_attempt_key (request_id) VALUES (claimed) ON CONFLICT DO NOTHING;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'The request is already claimed' USING ERRCODE = 'JP731';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER claim_transfer_key AFTER INSERT ON bank_transfer
    FOR EACH ROW EXECUTE FUNCTION claim_attempt_key();

CREATE TRIGGER claim_payout_key AFTER INSERT ON payout_attempt
    FOR EACH ROW EXECUTE FUNCTION claim_attempt_key();
