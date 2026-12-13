CREATE TABLE ledger_hold (
    hold_key text PRIMARY KEY,
    account_type text NOT NULL,
    account_owner text NOT NULL,
    currency text NOT NULL DEFAULT 'KRW',
    authorized bigint NOT NULL CHECK (authorized > 0),
    captured bigint NOT NULL DEFAULT 0 CHECK (captured >= 0),
    released bigint NOT NULL DEFAULT 0 CHECK (released >= 0),
    counter_lines jsonb NOT NULL,
    status text NOT NULL DEFAULT 'OPEN' CHECK (status IN ('OPEN', 'CAPTURED', 'RELEASED', 'EXPIRED')),
    expires_at timestamptz NOT NULL,
    opened_at timestamptz NOT NULL DEFAULT now(),
    opened_by text NOT NULL,
    ended_at timestamptz,
    ended_by text,
    ended_reason text,
    entry_key text,
    CHECK (captured + released <= authorized),
    CHECK ((status = 'OPEN') = (ended_at IS NULL)),
    CHECK ((status = 'OPEN') = (captured + released < authorized)),
    CHECK ((ended_at IS NULL) = (ended_by IS NULL) AND (ended_at IS NULL) = (ended_reason IS NULL))
);

CREATE INDEX ledger_hold_open_by_expiry ON ledger_hold (expires_at) WHERE status = 'OPEN';

CREATE INDEX ledger_hold_open_of_an_account ON ledger_hold (account_type, account_owner, currency) WHERE status = 'OPEN';
