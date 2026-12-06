CREATE TABLE merchant_reconciliation_schedule (
    schedule boolean PRIMARY KEY DEFAULT true CHECK (schedule),
    every_seconds integer NOT NULL CHECK (every_seconds BETWEEN 60 AND 86400),
    changed_at timestamptz NOT NULL
);

CREATE TABLE merchant_reconciliation_schedule_change (
    change_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    every_seconds_before integer NOT NULL,
    every_seconds_after integer NOT NULL,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    staff text NOT NULL,
    changed_at timestamptz NOT NULL DEFAULT now()
);

CREATE FUNCTION merchant_reconciliation_schedule_change_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of merchant_reconciliation_schedule_change is neither changed nor deleted';
END;
$$;

CREATE TRIGGER merchant_reconciliation_schedule_change_is_kept
    BEFORE UPDATE OR DELETE ON merchant_reconciliation_schedule_change
    FOR EACH ROW EXECUTE FUNCTION merchant_reconciliation_schedule_change_is_kept();
