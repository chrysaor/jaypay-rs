CREATE FUNCTION require_remittance() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM approved_remittance
        WHERE request_id = NEW.request_id
          AND source_bank = NEW.from_bank_name AND source_account = NEW.from_bank_account_number
          AND destination_bank = NEW.to_bank_name AND destination_account = NEW.to_bank_account_number
          AND amount = NEW.amount
    ) THEN
        RAISE EXCEPTION 'No matching remittance' USING ERRCODE = 'JP731';
    END IF;
    IF TG_OP = 'INSERT' THEN
        INSERT INTO admitted_remittance (request_id) VALUES (NEW.request_id);
    ELSIF NOT EXISTS (SELECT 1 FROM admitted_remittance WHERE request_id = NEW.request_id) THEN
        RAISE EXCEPTION 'The original transfer was never admitted' USING ERRCODE = 'JP731';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER admit_remittance AFTER INSERT ON bank_transfer
    FOR EACH ROW WHEN (NEW.status = 'PENDING') EXECUTE FUNCTION require_remittance();

CREATE TRIGGER check_remittance_before_send BEFORE UPDATE OF asks ON bank_transfer
    FOR EACH ROW WHEN (NEW.asks > OLD.asks) EXECUTE FUNCTION require_remittance();
