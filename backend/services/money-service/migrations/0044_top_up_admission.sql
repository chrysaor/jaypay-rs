CREATE TABLE top_up_admission (
    the_only_row boolean PRIMARY KEY DEFAULT true CHECK (the_only_row),
    closed_at timestamptz,
    closed_by text,
    CHECK ((closed_at IS NULL) = (closed_by IS NULL))
);

INSERT INTO top_up_admission DEFAULT VALUES;
