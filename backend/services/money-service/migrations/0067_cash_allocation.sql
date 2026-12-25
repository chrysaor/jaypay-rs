SET LOCAL lock_timeout = '5s';

CREATE TABLE cash_allocation (
    account text NOT NULL CHECK (btrim(account) <> ''),
    currency text NOT NULL CHECK (currency = 'KRW'),
    request_id text NOT NULL CHECK (btrim(request_id) <> ''),
    statement_day date NOT NULL,
    revision integer NOT NULL CHECK (revision > 0),
    batch_id text CHECK (btrim(batch_id) <> ''),
    recorded_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account, currency, request_id),
    UNIQUE (account, currency, batch_id)
);

CREATE TABLE cash_allocation_bank (
    account text NOT NULL,
    currency text NOT NULL,
    request_id text NOT NULL,
    transaction_number bigint NOT NULL CHECK (transaction_number > 0),
    amount bigint NOT NULL CHECK (amount <> 0),
    booked_second bigint NOT NULL,
    booked_nanosecond integer NOT NULL CHECK (booked_nanosecond BETWEEN 0 AND 999999999),
    PRIMARY KEY (account, currency, transaction_number),
    FOREIGN KEY (account, currency, request_id) REFERENCES cash_allocation
);

CREATE INDEX cash_allocation_bank_of_request ON cash_allocation_bank (account, currency, request_id);

CREATE TABLE expected_cash_movement (
    movement text PRIMARY KEY CHECK (btrim(movement) <> ''),
    account text NOT NULL,
    currency text NOT NULL,
    request_id text NOT NULL,
    line_id bigint NOT NULL UNIQUE REFERENCES ledger_line (line_id),
    entry_key text NOT NULL CHECK (btrim(entry_key) <> ''),
    amount bigint NOT NULL CHECK (amount <> 0),
    FOREIGN KEY (account, currency, request_id) REFERENCES cash_allocation
);

CREATE INDEX expected_cash_movement_of_request ON expected_cash_movement (account, currency, request_id);

GRANT SELECT, INSERT ON cash_allocation, cash_allocation_bank, expected_cash_movement TO money_service;
