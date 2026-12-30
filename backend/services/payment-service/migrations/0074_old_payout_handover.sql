SET LOCAL lock_timeout = '5s';

CREATE TABLE old_payout_handover (
    payment_id bigint PRIMARY KEY REFERENCES payment (payment_id),
    run_id uuid NOT NULL,
    sent bigint NOT NULL CHECK (sent > 0),
    attempts text[] NOT NULL CHECK (cardinality(attempts) BETWEEN 1 AND 100),
    staff text NOT NULL CHECK (length(btrim(staff)) BETWEEN 1 AND 200),
    reason_code text NOT NULL CHECK (reason_code <> ''),
    reason text NOT NULL CHECK (reason <> ''),
    reference text,
    asked_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    handed_over_at timestamptz,
    refused_as text CHECK (refused_as <> ''),
    refused_at timestamptz,
    CONSTRAINT old_payout_handover_is_refused_whole
        CHECK ((refused_as IS NULL) = (refused_at IS NULL)),
    CONSTRAINT old_payout_handover_ends_one_way
        CHECK (handed_over_at IS NULL OR refused_as IS NULL)
);
