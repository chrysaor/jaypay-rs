SET LOCAL lock_timeout = '5s';

CREATE TABLE old_payout_sender_closure (
    closed boolean PRIMARY KEY DEFAULT true CHECK (closed),
    closed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    staff text NOT NULL CHECK (length(btrim(staff)) BETWEEN 1 AND 200),
    reason_code text NOT NULL CHECK (reason_code <> ''),
    reason text NOT NULL CHECK (reason <> ''),
    reference text,
    service text NOT NULL CHECK (service <> ''),
    refused bigint NOT NULL DEFAULT 0 CHECK (refused >= 0),
    last_refused_at timestamptz,
    last_refused_request_id text,
    CONSTRAINT old_payout_sender_closure_names_its_last_refusal
        CHECK ((refused = 0) = (last_refused_at IS NULL)
           AND (refused = 0) = (last_refused_request_id IS NULL))
);
