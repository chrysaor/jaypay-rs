CREATE TABLE entry_not_posted (
    defect_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    entry_key text NOT NULL,
    reason text NOT NULL,
    met_at text NOT NULL,
    times bigint NOT NULL DEFAULT 1 CHECK (times > 0),
    first_at timestamptz NOT NULL DEFAULT now(),
    last_at timestamptz NOT NULL DEFAULT now(),
    closed_at timestamptz,
    closed_by text,
    closed_reason_code text,
    closed_reason text,
    closed_reference text,
    CHECK ((closed_at IS NULL) = (closed_by IS NULL)
        AND (closed_at IS NULL) = (closed_reason_code IS NULL)
        AND (closed_at IS NULL) = (closed_reason IS NULL))
);

CREATE UNIQUE INDEX entry_not_posted_open ON entry_not_posted (entry_key, reason, met_at) WHERE closed_at IS NULL;

CREATE INDEX entry_not_posted_newest ON entry_not_posted (last_at DESC) WHERE closed_at IS NULL;
