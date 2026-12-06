CREATE TABLE bank_account_change (
    change_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    membership_id text,
    account_before bigint,
    account_after bigint NOT NULL,
    changed_by text NOT NULL CHECK (changed_by IN ('STAFF', 'MEMBER', 'SYSTEM')),
    staff text,
    reason_code text,
    reason text,
    reference text,
    service text,
    changed_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT bank_account_change_names_who_changed_it CHECK (
        (changed_by = 'STAFF' AND staff IS NOT NULL AND reason_code IS NOT NULL AND reason IS NOT NULL AND service IS NULL)
        OR (changed_by = 'MEMBER' AND staff IS NULL AND service IS NULL)
        OR (changed_by = 'SYSTEM' AND staff IS NULL AND reason_code IS NOT NULL AND reason IS NOT NULL AND service IS NOT NULL)
    )
);

CREATE INDEX bank_account_change_of_member ON bank_account_change (membership_id, change_id);

CREATE FUNCTION bank_account_change_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of bank_account_change is neither changed nor deleted';
END;
$$;

CREATE TRIGGER bank_account_change_is_kept BEFORE UPDATE OR DELETE ON bank_account_change
    FOR EACH ROW EXECUTE FUNCTION bank_account_change_is_kept();
