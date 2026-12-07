ALTER TABLE payout_stop ADD COLUMN cause text NOT NULL DEFAULT 'LEDGER_DOES_NOT_RECONCILE';
ALTER TABLE payout_stop ADD COLUMN merchant_id bigint;
ALTER TABLE payout_stop ADD COLUMN stopped_by text;
ALTER TABLE payout_stop ADD COLUMN reason_code text;
ALTER TABLE payout_stop ADD COLUMN reference text;

ALTER TABLE payout_stop ADD CONSTRAINT payout_stop_cause_known
    CHECK (cause IN ('LEDGER_DOES_NOT_RECONCILE', 'STAFF'));

ALTER TABLE payout_stop ADD CONSTRAINT payout_stop_by_staff_names_who_and_why
    CHECK (
        (cause = 'STAFF' AND coalesce(length(btrim(stopped_by)), 0) > 0 AND coalesce(length(btrim(reason_code)), 0) > 0)
        OR (cause <> 'STAFF' AND stopped_by IS NULL AND reason_code IS NULL AND reference IS NULL AND merchant_id IS NULL)
    );

CREATE UNIQUE INDEX payout_stop_one_in_force_for_each_scope
    ON payout_stop (merchant_id) NULLS NOT DISTINCT
    WHERE lifted_at IS NULL;

DROP INDEX payout_stop_one_in_force;

CREATE FUNCTION payout_stop_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'A row of payout_stop is not deleted';
    END IF;
    IF OLD.lifted_at IS NOT NULL
        OR NEW.stop_id IS DISTINCT FROM OLD.stop_id
        OR NEW.stopped_at IS DISTINCT FROM OLD.stopped_at
        OR NEW.reason IS DISTINCT FROM OLD.reason
        OR NEW.cause IS DISTINCT FROM OLD.cause
        OR NEW.merchant_id IS DISTINCT FROM OLD.merchant_id
        OR NEW.stopped_by IS DISTINCT FROM OLD.stopped_by
        OR NEW.reason_code IS DISTINCT FROM OLD.reason_code
        OR NEW.reference IS DISTINCT FROM OLD.reference THEN
        RAISE EXCEPTION 'A row of payout_stop only gets its lift, once';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER payout_stop_is_kept
    BEFORE UPDATE OR DELETE ON payout_stop
    FOR EACH ROW EXECUTE FUNCTION payout_stop_is_kept();
