SET LOCAL lock_timeout = '5s';

CREATE TABLE cash_genesis (
    the_only_row boolean PRIMARY KEY DEFAULT true CHECK (the_only_row),
    account text NOT NULL CHECK (btrim(account) <> ''),
    currency text NOT NULL CHECK (currency = 'KRW'),
    source text NOT NULL CHECK (btrim(source) <> ''),
    statement_day date NOT NULL,
    revision integer NOT NULL CHECK (revision > 0),
    document text NOT NULL CHECK (btrim(document) <> ''),
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    bank_close bigint NOT NULL,
    listed_at timestamptz NOT NULL,
    basis_id bigint NOT NULL REFERENCES bank_balance_accepted_basis,
    ledger_cut_off timestamptz NOT NULL,
    ledger_watermark xid8 NOT NULL,
    ledger_balance bigint NOT NULL,
    walk_from xid8 NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT cash_genesis_walks_from_no_later_than_its_watermark CHECK (walk_from <= ledger_watermark)
);

CREATE TABLE cash_statement_pin (
    account text NOT NULL CHECK (btrim(account) <> ''),
    currency text NOT NULL CHECK (currency = 'KRW'),
    statement_day date NOT NULL,
    revision integer NOT NULL CHECK (revision > 0),
    source text NOT NULL CHECK (btrim(source) <> ''),
    document text NOT NULL CHECK (btrim(document) <> ''),
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    opening_balance bigint NOT NULL,
    closing_balance bigint NOT NULL,
    line_count bigint NOT NULL CHECK (line_count >= 0),
    listed_at timestamptz NOT NULL,
    pinned_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account, currency, statement_day, revision),
    CONSTRAINT cash_statement_pin_names_a_document_once UNIQUE (source, document)
);

CREATE TABLE cash_pass (
    the_only_row boolean PRIMARY KEY DEFAULT true CHECK (the_only_row),
    lease_id uuid,
    leased_by text,
    leased_until timestamptz,
    looked_at timestamptz,
    incomplete_reason text CHECK (incomplete_reason IN (
        'BANKING_DID_NOT_ANSWER', 'LIST_IS_STALE', 'STATEMENT_NOT_KEPT', 'CHAIN_NOT_VERIFIED',
        'FINAL_DAY_CORRECTED', 'NO_ANCHOR', 'STORE_FAILED', 'BANK_DISAGREES', 'DAY_NOT_LISTED',
        'STATEMENT_TOO_LARGE', 'START_NOT_THE_LEDGER'
    )),
    incomplete_day date,
    incomplete_since timestamptz,
    stopped_on bytea CHECK (octet_length(stopped_on) = 32),
    stopped_times integer NOT NULL DEFAULT 0 CHECK (stopped_times >= 0),
    read_again_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT cash_pass_is_leased_whole CHECK (num_nonnulls(lease_id, leased_by, leased_until) IN (0, 3)),
    CONSTRAINT cash_pass_is_incomplete_since_a_time CHECK (
        (incomplete_reason IS NULL) = (incomplete_since IS NULL)
        AND (incomplete_day IS NULL OR incomplete_reason IS NOT NULL)
    ),
    CONSTRAINT cash_pass_waits_to_read_again_what_it_stopped_on CHECK (
        (stopped_on IS NULL) = (read_again_at IS NULL)
        AND (stopped_on IS NULL) = (stopped_times = 0)
        AND (stopped_on IS NULL OR incomplete_reason IS NOT NULL)
    )
);

INSERT INTO cash_pass (incomplete_reason, incomplete_since) VALUES ('NO_ANCHOR', now());

GRANT SELECT, INSERT ON cash_genesis, cash_statement_pin TO money_service;
GRANT SELECT ON cash_pass TO money_service;
GRANT UPDATE (lease_id, leased_by, leased_until, looked_at, incomplete_reason, incomplete_day, incomplete_since,
    stopped_on, stopped_times, read_again_at) ON cash_pass TO money_service;
