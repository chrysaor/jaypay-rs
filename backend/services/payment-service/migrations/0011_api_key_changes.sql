CREATE TABLE merchant_api_key_change (
    change_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    merchant_id bigint NOT NULL,
    key_id bigint NOT NULL,
    action text NOT NULL CHECK (action IN ('ISSUED', 'REVOKED')),
    changed_by text NOT NULL CHECK (changed_by IN ('STAFF', 'MEMBER', 'SYSTEM')),
    staff text,
    reason_code text,
    reason text,
    reference text,
    service text,
    changed_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT merchant_api_key_change_names_who_changed_it CHECK (
        (changed_by = 'STAFF' AND staff IS NOT NULL AND reason_code IS NOT NULL AND reason IS NOT NULL AND service IS NULL)
        OR (changed_by = 'MEMBER' AND staff IS NULL AND service IS NULL)
        OR (changed_by = 'SYSTEM' AND staff IS NULL AND reason_code IS NOT NULL AND reason IS NOT NULL AND service IS NOT NULL)
    )
);

CREATE INDEX merchant_api_key_change_of_merchant ON merchant_api_key_change (merchant_id, change_id);

CREATE FUNCTION merchant_api_key_change_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of merchant_api_key_change is neither changed nor deleted';
END;
$$;

CREATE TRIGGER merchant_api_key_change_is_kept BEFORE UPDATE OR DELETE ON merchant_api_key_change
    FOR EACH ROW EXECUTE FUNCTION merchant_api_key_change_is_kept();
