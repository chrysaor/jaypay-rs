CREATE TABLE top_up (
    request_id text PRIMARY KEY,
    membership_id text NOT NULL,
    amount bigint NOT NULL,
    requested_at timestamptz NOT NULL DEFAULT now(),
    copied_status text,
    CHECK (copied_status IN ('PENDING', 'SUCCEEDED', 'FAILED', 'ROLLBACK_UNCONFIRMED', 'CHARGE_REFUSED_BUT_MOVED'))
);

CREATE INDEX top_up_of_member ON top_up (membership_id, requested_at DESC, request_id);

INSERT INTO top_up (request_id, membership_id, amount, requested_at)
SELECT id, state -> 'order' ->> 'member', (state -> 'order' ->> 'amount')::bigint, started_at
FROM outlast_saga
WHERE kind = 'top-up';

CREATE TABLE old_top_up_copy (
    only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    rounds bigint NOT NULL DEFAULT 0,
    copied bigint NOT NULL DEFAULT 0,
    running bigint NOT NULL DEFAULT 0,
    last_round_at timestamptz,
    finished_at timestamptz
);

INSERT INTO old_top_up_copy DEFAULT VALUES;
