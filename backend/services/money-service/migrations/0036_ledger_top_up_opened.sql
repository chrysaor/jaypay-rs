CREATE TABLE ledger_top_up_opened (
    request_id text PRIMARY KEY,
    opened_by text NOT NULL,
    opened_at timestamptz NOT NULL DEFAULT now()
);
