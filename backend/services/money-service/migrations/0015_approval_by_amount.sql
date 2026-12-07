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

CREATE FUNCTION approval_decision_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of approval_decision is neither changed nor deleted';
END;
$$;

CREATE TRIGGER approval_decision_is_kept BEFORE UPDATE OR DELETE ON approval_decision
    FOR EACH ROW EXECUTE FUNCTION approval_decision_is_kept();

CREATE TABLE staff_alone_action (
    action_key text PRIMARY KEY,
    staff text NOT NULL,
    business_day date NOT NULL,
    service text NOT NULL,
    action text NOT NULL,
    subject text NOT NULL,
    amount bigint NOT NULL CHECK (amount >= 0),
    recorded_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX staff_alone_action_of_day ON staff_alone_action (staff, business_day);

CREATE TABLE ledger_adjustment (
    adjustment_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    entry_key varchar(255) NOT NULL UNIQUE REFERENCES ledger_entry,
    amount bigint NOT NULL CHECK (amount > 0),
    incident text NOT NULL,
    proposed_by text NOT NULL,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text NOT NULL,
    approval_id bigint UNIQUE REFERENCES approval_request,
    adjusted_at timestamptz NOT NULL DEFAULT now()
);

CREATE FUNCTION ledger_adjustment_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of ledger_adjustment is neither changed nor deleted';
END;
$$;

CREATE TRIGGER ledger_adjustment_is_kept BEFORE UPDATE OR DELETE ON ledger_adjustment
    FOR EACH ROW EXECUTE FUNCTION ledger_adjustment_is_kept();

CREATE TABLE bank_claim (
    debit_request_id varchar(255) PRIMARY KEY,
    refund_request_id varchar(255) NOT NULL UNIQUE,
    membership_id varchar(255) NOT NULL,
    amount bigint NOT NULL CHECK (amount > 0),
    status text NOT NULL CHECK (status IN ('OPEN', 'SETTLED', 'RECOVERABLE')),
    opened_at timestamptz NOT NULL DEFAULT now(),
    answered_at timestamptz
);
