CREATE TABLE membership_change (
    change_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    membership_id bigint NOT NULL,
    field text NOT NULL CHECK (field IN ('NAME', 'EMAIL', 'ADDRESS', 'VALID', 'CORP')),
    value_before text,
    value_after text,
    changed_by text NOT NULL CHECK (changed_by IN ('STAFF', 'MEMBER', 'SYSTEM')),
    staff text,
    reason_code text,
    reason text,
    reference text,
    service text,
    changed_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT membership_change_names_who_changed_it CHECK (
        (changed_by = 'STAFF' AND staff IS NOT NULL AND reason_code IS NOT NULL AND reason IS NOT NULL AND service IS NULL)
        OR (changed_by = 'MEMBER' AND staff IS NULL AND service IS NULL)
        OR (changed_by = 'SYSTEM' AND staff IS NULL AND reason_code IS NOT NULL AND reason IS NOT NULL AND service IS NOT NULL)
    )
);

CREATE INDEX membership_change_of_member ON membership_change (membership_id, change_id);

CREATE FUNCTION membership_change_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of membership_change is neither changed nor deleted';
END;
$$;

CREATE TRIGGER membership_change_is_kept BEFORE UPDATE OR DELETE ON membership_change
    FOR EACH ROW EXECUTE FUNCTION membership_change_is_kept();
