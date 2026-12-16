CREATE TABLE approval_request (
    approval_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    action text NOT NULL,
    subject text NOT NULL,
    amount bigint NOT NULL CHECK (amount >= 0),
    needed text NOT NULL CHECK (needed IN ('SECOND_PERSON', 'SECOND_PERSON_AND_ADMIN')),
    why text NOT NULL CHECK (why IN ('AMOUNT', 'ALONE_LIMIT_REACHED', 'ALONE_BOOK_UNANSWERED')),
    requested_by text NOT NULL,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text NOT NULL,
    detail jsonb NOT NULL,
    status text NOT NULL CHECK (status IN ('WAITING', 'APPROVED', 'CARRIED_OUT', 'REFUSED', 'CANCELLED', 'EXPIRED', 'OVERTAKEN')),
    outcome text,
    requested_at timestamptz NOT NULL DEFAULT now(),
    approved_at timestamptz,
    ended_at timestamptz
);

CREATE UNIQUE INDEX approval_request_open_per_subject ON approval_request (subject)
    WHERE status IN ('WAITING', 'APPROVED');

CREATE INDEX approval_request_by_status ON approval_request (status, approval_id);

CREATE TABLE approval_decision (
    decision_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    approval_id bigint NOT NULL REFERENCES approval_request,
    decision text NOT NULL CHECK (decision IN ('REQUESTED', 'APPROVED', 'APPROVED_AS_ADMIN', 'REFUSED', 'CANCELLED', 'EXPIRED', 'OVERTAKEN', 'CARRIED_OUT')),
    staff text,
    reason_code text,
    reason text,
    reference text,
    decided_at timestamptz NOT NULL DEFAULT now(),
    CHECK (
        (decision IN ('EXPIRED', 'OVERTAKEN', 'CARRIED_OUT') AND staff IS NULL)
        OR (decision NOT IN ('EXPIRED', 'OVERTAKEN', 'CARRIED_OUT') AND staff IS NOT NULL AND reason_code IS NOT NULL AND reason IS NOT NULL)
    )
);

CREATE INDEX approval_decision_of_request ON approval_decision (approval_id, decision_id);

CREATE TABLE top_up_review_action (
    action_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    request_id text NOT NULL,
    action text NOT NULL CHECK (action IN ('RESOLVE', 'ASK_AGAIN')),
    outcome text NOT NULL,
    observed text,
    staff text NOT NULL,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    approval_id bigint REFERENCES approval_request,
    acted_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX top_up_review_action_of_top_up ON top_up_review_action (request_id, action_id);

CREATE TABLE top_up_review_pending (
    request_id text PRIMARY KEY,
    action text NOT NULL CHECK (action IN ('CHARGED', 'REFUNDED', 'ASK_AGAIN')),
    lease_id uuid NOT NULL,
    leased_until timestamptz NOT NULL,
    staff text NOT NULL,
    started_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE handover_comparison (
    comparison_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    asked_by text,
    started_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    failure text,
    copy_finished boolean,
    compared bigint,
    in_flight bigint,
    ledger_refused bigint,
    old_top_ups bigint,
    old_top_ups_not_copied_yet bigint,
    succeeded bigint,
    succeeded_amount bigint,
    credited bigint,
    credited_amount bigint,
    waiting_for_a_person bigint,
    waiting_for_a_person_amount bigint,
    held bigint,
    held_amount bigint,
    differences bigint,
    money_service_drained boolean,
    money_service_left jsonb
);

CREATE TABLE handover_difference (
    comparison_id bigint NOT NULL REFERENCES handover_comparison,
    request_id text NOT NULL,
    kind text NOT NULL CHECK (kind IN ('ONLY_ON_THE_LEDGER', 'ONLY_IN_WALLET_SERVICE', 'TOP_UP_DIFFERS', 'RUN_BY_BOTH', 'OLD_TOP_UP_NOT_COPIED', 'OLD_TOP_UP_DIFFERS')),
    wallet_service text,
    money_service text,
    PRIMARY KEY (comparison_id, request_id, kind)
);

ALTER TABLE old_top_up_copy ADD COLUMN comparison_claimed_at timestamptz;
