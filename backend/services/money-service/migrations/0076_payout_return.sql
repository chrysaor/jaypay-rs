SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_return (
    payment_id bigint PRIMARY KEY REFERENCES payout_movement,
    return_number bigint NOT NULL UNIQUE CHECK (return_number > 0),
    recorded_at timestamptz NOT NULL DEFAULT now()
);

GRANT SELECT, INSERT ON payout_return TO money_service;
