SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_handover (
    payment_id bigint PRIMARY KEY REFERENCES payout_batch_input (payment_id),
    merchant_id bigint NOT NULL,
    sent bigint NOT NULL CHECK (sent > 0),
    attempts text[] NOT NULL CHECK (cardinality(attempts) BETWEEN 1 AND 100),
    run_id uuid NOT NULL,
    staff text NOT NULL CHECK (length(btrim(staff)) BETWEEN 1 AND 200),
    reason_code text NOT NULL CHECK (reason_code <> ''),
    reason text NOT NULL CHECK (reason <> ''),
    reference text,
    service text NOT NULL CHECK (service <> ''),
    handed_over_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

GRANT SELECT, INSERT ON payout_handover TO money_service;
