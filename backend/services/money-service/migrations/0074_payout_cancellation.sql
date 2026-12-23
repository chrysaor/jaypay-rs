SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_cancellation (
    payment_id bigint PRIMARY KEY REFERENCES payout_reservation,
    transaction_number bigint NOT NULL UNIQUE CHECK (transaction_number > 0),
    recorded_at timestamptz NOT NULL DEFAULT now()
);

GRANT SELECT, INSERT ON payout_cancellation TO money_service;
