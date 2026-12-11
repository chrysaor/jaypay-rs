CREATE TABLE ledger_command (
    scope text NOT NULL,
    business_id text NOT NULL,
    operation text NOT NULL,
    caller text,
    fingerprint text NOT NULL,
    fingerprint_version smallint NOT NULL,
    result text NOT NULL,
    entry_keys text[] NOT NULL DEFAULT '{}',
    recorded_at timestamptz NOT NULL DEFAULT now(),
    result_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (scope, business_id)
);
