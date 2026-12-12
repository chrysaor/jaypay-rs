CREATE TABLE ledger_fact (
    event_id uuid PRIMARY KEY,
    entry_key varchar(255) NOT NULL UNIQUE REFERENCES ledger_entry (entry_key),
    published_at timestamptz NOT NULL
);
