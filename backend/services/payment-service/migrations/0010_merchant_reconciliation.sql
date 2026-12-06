CREATE TABLE merchant_reconciliation_mismatch (
    mismatch_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    merchant_id bigint,
    equation text NOT NULL,
    expected bigint NOT NULL,
    in_flight bigint NOT NULL,
    found bigint NOT NULL,
    first_seen_at timestamptz NOT NULL,
    last_checked_at timestamptz NOT NULL,
    resolved_at timestamptz
);

CREATE UNIQUE INDEX merchant_reconciliation_mismatch_open
    ON merchant_reconciliation_mismatch (merchant_id, equation) NULLS NOT DISTINCT
    WHERE resolved_at IS NULL;

CREATE TABLE merchant_reconciliation_run (
    run boolean PRIMARY KEY DEFAULT true CHECK (run),
    checked_at timestamptz NOT NULL,
    up_to bigint NOT NULL
);

ALTER TABLE review_action ALTER COLUMN payment_id DROP NOT NULL;

ALTER TABLE review_action ADD COLUMN merchant_id bigint;
