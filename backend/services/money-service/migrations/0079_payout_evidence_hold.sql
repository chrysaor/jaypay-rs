SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_evidence_hold (
    payment_id bigint PRIMARY KEY REFERENCES payout_obligation,
    attempt_key text NOT NULL UNIQUE CHECK (attempt_key ~ '^[a-zA-Z0-9_-]{1,64}$'),
    account_id bigint NOT NULL CHECK (account_id > 0),
    prior_grant boolean NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT now()
);

GRANT SELECT, INSERT ON payout_evidence_hold TO money_service;
