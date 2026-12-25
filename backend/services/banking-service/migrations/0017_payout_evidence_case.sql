SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_evidence_case (
    attempt_key text PRIMARY KEY REFERENCES payout_attempt (attempt_key),
    initial_reason text NOT NULL CHECK (initial_reason IN ('CONTRADICTORY', 'MULTIPLE')),
    assignee text NOT NULL CHECK (assignee ~ '^[a-zA-Z0-9_-]{1,64}$'),
    opened_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    review_at timestamptz NOT NULL CHECK (isfinite(review_at) AND review_at > opened_at)
);
