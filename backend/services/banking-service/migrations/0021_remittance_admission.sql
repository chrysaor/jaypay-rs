CREATE TABLE approved_remittance (
    remittance_id uuid PRIMARY KEY,
    request_id text GENERATED ALWAYS AS ('remittance-' || remittance_id::text || '-transfer') STORED UNIQUE,
    source_bank text NOT NULL,
    source_account text NOT NULL,
    destination_bank text NOT NULL,
    destination_account text NOT NULL,
    amount bigint NOT NULL CHECK (amount > 0)
);

CREATE TABLE admitted_remittance (
    request_id text PRIMARY KEY REFERENCES approved_remittance (request_id)
);
