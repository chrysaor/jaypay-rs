SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_cancellation_delivery (
    attempt_key text PRIMARY KEY REFERENCES payout_attempt (attempt_key),
    payment_id bigint NOT NULL,
    merchant_id bigint NOT NULL,
    account_id bigint NOT NULL,
    amount bigint NOT NULL,
    currency text NOT NULL,
    control_incarnation uuid NOT NULL,
    control_revision bigint NOT NULL,
    obligation_revision bigint NOT NULL,
    transaction_number bigint NOT NULL CHECK (transaction_number > 0),
    state text NOT NULL DEFAULT 'PENDING' CHECK (state IN ('PENDING', 'HELD', 'ACKNOWLEDGED')),
    generation bigint NOT NULL DEFAULT 0 CHECK (generation >= 0),
    due_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    acknowledged_at timestamptz,
    hold_queued_at timestamptz,
    hold_acknowledged_at timestamptz,
    CHECK (state <> 'ACKNOWLEDGED' OR acknowledged_at IS NOT NULL),
    CHECK (state <> 'PENDING' OR acknowledged_at IS NULL),
    CHECK ((state = 'HELD') = (hold_queued_at IS NOT NULL)),
    CHECK (hold_acknowledged_at IS NULL OR hold_queued_at IS NOT NULL)
);

CREATE INDEX payout_cancellation_delivery_due
    ON payout_cancellation_delivery ((state = 'ACKNOWLEDGED'), due_at, attempt_key)
    WHERE hold_acknowledged_at IS NULL;
