CREATE TABLE entry_not_posted (
    entry_key text NOT NULL,
    reason text NOT NULL,
    met_at text NOT NULL,
    times bigint NOT NULL DEFAULT 1 CHECK (times > 0),
    first_at timestamptz NOT NULL DEFAULT now(),
    last_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (entry_key, reason, met_at)
);

CREATE INDEX entry_not_posted_newest ON entry_not_posted (last_at DESC);
