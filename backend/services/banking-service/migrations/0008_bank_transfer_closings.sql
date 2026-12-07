CREATE TABLE bank_transfer_closing (
    closing_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    request_id text NOT NULL,
    action text NOT NULL CHECK (action IN ('VOID', 'CLOSE_AS_NOT_PAID')),
    transfer_status text NOT NULL,
    changed_by text NOT NULL CHECK (changed_by IN ('STAFF', 'SYSTEM')),
    staff text,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    service text NOT NULL,
    changed_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT bank_transfer_closing_names_who_closed_it CHECK (
        (changed_by = 'STAFF' AND staff IS NOT NULL)
        OR (changed_by = 'SYSTEM' AND action = 'VOID' AND staff IS NULL AND reference IS NULL)
    ),
    CONSTRAINT bank_transfer_closing_once UNIQUE (request_id, action)
);

CREATE FUNCTION bank_transfer_closing_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of bank_transfer_closing is neither changed nor deleted';
END;
$$;

CREATE TRIGGER bank_transfer_closing_is_kept BEFORE UPDATE OR DELETE ON bank_transfer_closing
    FOR EACH ROW EXECUTE FUNCTION bank_transfer_closing_is_kept();
