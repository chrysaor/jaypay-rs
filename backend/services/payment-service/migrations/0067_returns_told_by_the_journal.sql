SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_preparation ADD COLUMN return_told_at timestamptz;

CREATE TABLE payout_return_walk (
    only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    walk_after text,
    walk_until text,
    ledger_incarnation text,
    moved_at timestamptz,
    held_by text,
    held_at timestamptz,
    CHECK ((held_by IS NULL) = (held_at IS NULL))
);

INSERT INTO payout_return_walk DEFAULT VALUES;

ALTER TABLE payment_ledger_late_payout ADD COLUMN returned_at timestamptz;
