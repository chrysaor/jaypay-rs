CREATE TABLE settlement_export (
    export_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    staff text NOT NULL CHECK (length(btrim(staff)) > 0),
    staff_role text NOT NULL,
    staff_groups text NOT NULL,
    view text NOT NULL,
    list text NOT NULL,
    filter text NOT NULL,
    format text NOT NULL,
    member_ids text NOT NULL CHECK (member_ids IN ('WHOLE', 'MASKED')),
    outcome text NOT NULL CHECK (outcome IN ('EXPORTED', 'TOO_MANY_ROWS')),
    row_count bigint NOT NULL CHECK (row_count >= 0),
    file_name text,
    exported_at timestamptz NOT NULL DEFAULT now()
);

CREATE FUNCTION settlement_export_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of settlement_export is neither changed nor deleted';
END;
$$;

CREATE TRIGGER settlement_export_is_kept
    BEFORE UPDATE OR DELETE ON settlement_export
    FOR EACH ROW EXECUTE FUNCTION settlement_export_is_kept();

CREATE TRIGGER settlement_export_is_not_emptied
    BEFORE TRUNCATE ON settlement_export
    FOR EACH STATEMENT EXECUTE FUNCTION settlement_export_is_kept();
