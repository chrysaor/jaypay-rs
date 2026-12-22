SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_budget_limit (
    incarnation uuid NOT NULL,
    round_id bigint NOT NULL CHECK (round_id > 0),
    currency text NOT NULL CHECK (currency = 'KRW'),
    merchant_id bigint,
    round_count bigint NOT NULL CHECK (round_count >= 0),
    round_amount bigint NOT NULL CHECK (round_amount >= 0),
    unresolved_count bigint NOT NULL CHECK (unresolved_count >= 0),
    unresolved_amount bigint NOT NULL CHECK (unresolved_amount >= 0),
    UNIQUE NULLS NOT DISTINCT (currency, merchant_id)
);

CREATE TABLE payout_reservation (
    payment_id bigint PRIMARY KEY REFERENCES payout_obligation,
    attempt_key text NOT NULL UNIQUE CHECK (attempt_key ~ '^[a-zA-Z0-9_-]{1,64}$'),
    sent bigint NOT NULL CHECK (sent > 0),
    currency text NOT NULL CHECK (currency = 'KRW'),
    merchant_id bigint NOT NULL,
    incarnation uuid NOT NULL,
    control_revision bigint NOT NULL CHECK (control_revision > 0),
    round_id bigint NOT NULL CHECK (round_id > 0),
    recorded_at timestamptz NOT NULL DEFAULT now()
);

GRANT SELECT ON payout_budget_limit TO money_service;
GRANT SELECT, INSERT ON payout_reservation TO money_service;
