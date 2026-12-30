SET LOCAL lock_timeout = '5s';

CREATE TABLE single_payout_grant_closure (
    closed boolean PRIMARY KEY DEFAULT true CHECK (closed),
    closed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    staff text NOT NULL CHECK (length(btrim(staff)) BETWEEN 1 AND 200),
    reason_code text NOT NULL CHECK (reason_code <> ''),
    reason text NOT NULL CHECK (reason <> ''),
    reference text,
    service text NOT NULL CHECK (service <> ''),
    refused bigint NOT NULL DEFAULT 0 CHECK (refused >= 0),
    last_refused_at timestamptz,
    last_refused_attempt_key text,
    CONSTRAINT single_payout_grant_closure_names_its_last_refusal
        CHECK ((refused = 0) = (last_refused_at IS NULL)
           AND (refused = 0) = (last_refused_attempt_key IS NULL))
);

GRANT SELECT, INSERT ON single_payout_grant_closure TO money_service;
GRANT UPDATE (refused, last_refused_at, last_refused_attempt_key)
    ON single_payout_grant_closure TO money_service;
