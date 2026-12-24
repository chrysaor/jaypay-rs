SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_movement_delivery (
    attempt_key text PRIMARY KEY REFERENCES payout_attempt (attempt_key),
    transaction_number bigint CHECK (transaction_number > 0),
    state text NOT NULL DEFAULT 'PENDING' CHECK (state IN ('PENDING', 'HELD', 'ACKNOWLEDGED')),
    generation bigint NOT NULL DEFAULT 0 CHECK (generation >= 0),
    due_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    acknowledged_at timestamptz,
    CHECK (state <> 'ACKNOWLEDGED' OR acknowledged_at IS NOT NULL),
    CHECK (acknowledged_at IS NULL OR (transaction_number IS NOT NULL AND state <> 'PENDING'))
);

CREATE INDEX payout_movement_delivery_due ON payout_movement_delivery (due_at, attempt_key)
    WHERE state = 'PENDING';
