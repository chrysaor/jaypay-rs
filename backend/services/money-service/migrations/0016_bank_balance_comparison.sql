CREATE TABLE bank_balance_comparison (
    comparison_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    day date NOT NULL UNIQUE,
    outcome text NOT NULL CHECK (outcome IN (
        'STATEMENT_NOT_RECONCILED', 'BANKING_DID_NOT_ANSWER', 'AGREES', 'EXPLAINED', 'DIFFERENCE_FOUND'
    )),
    attempts integer NOT NULL,
    cut_off timestamptz,
    statement_revision integer CHECK (statement_revision >= 1),
    ledger_balance bigint,
    bank_balance bigint,
    opening_balances bigint,
    statement_differences bigint,
    booked_after_the_cut_off bigint,
    payouts_in_flight bigint,
    remittances_in_flight bigint,
    top_ups_in_flight bigint,
    unexplained bigint,
    first_tried_at timestamptz NOT NULL DEFAULT now(),
    last_tried_at timestamptz NOT NULL DEFAULT now(),
    compared_at timestamptz,
    CONSTRAINT bank_balance_comparison_compared_with_its_figures CHECK (
        (outcome IN ('AGREES', 'EXPLAINED', 'DIFFERENCE_FOUND')) = (compared_at IS NOT NULL)
        AND (compared_at IS NULL) = (unexplained IS NULL)
        AND (compared_at IS NULL) = (cut_off IS NULL)
        AND (compared_at IS NULL) = (statement_revision IS NULL)
        AND (compared_at IS NULL) = (ledger_balance IS NULL)
        AND (compared_at IS NULL) = (bank_balance IS NULL)
    )
);

CREATE TABLE bank_balance_difference (
    difference_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    day date NOT NULL UNIQUE REFERENCES bank_balance_comparison (day),
    amount bigint NOT NULL CHECK (amount <> 0),
    state text NOT NULL CHECK (state IN ('OPEN', 'INVESTIGATING', 'RESOLVED')),
    found_at timestamptz NOT NULL DEFAULT now(),
    resolution text CHECK (resolution IN ('CLOSED_BY_A_LATER_DAY', 'RESOLVED_BY_STAFF')),
    closed_by_day date,
    resolved_at timestamptz,
    CONSTRAINT bank_balance_difference_resolved_with_a_resolution CHECK (
        (state = 'RESOLVED') = (resolution IS NOT NULL)
        AND (state = 'RESOLVED') = (resolved_at IS NOT NULL)
        AND coalesce(resolution = 'CLOSED_BY_A_LATER_DAY', false) = (closed_by_day IS NOT NULL)
    )
);

CREATE INDEX bank_balance_difference_unresolved ON bank_balance_difference (day) WHERE state <> 'RESOLVED';

CREATE TABLE bank_balance_difference_change (
    change_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    difference_id bigint NOT NULL REFERENCES bank_balance_difference,
    action text NOT NULL CHECK (action IN ('FOUND', 'INVESTIGATE', 'RESOLVE', 'CLOSED_BY_A_LATER_DAY')),
    state_before text CHECK (state_before IN ('OPEN', 'INVESTIGATING')),
    state_after text NOT NULL CHECK (state_after IN ('OPEN', 'INVESTIGATING', 'RESOLVED')),
    changed_by text NOT NULL CHECK (changed_by IN ('STAFF', 'SYSTEM')),
    staff text,
    service text,
    reason_code text NOT NULL,
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 1000),
    reference text CHECK (length(reference) BETWEEN 1 AND 200),
    changed_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT bank_balance_difference_change_names_who CHECK (
        (changed_by = 'STAFF') = (staff IS NOT NULL)
        AND (changed_by = 'SYSTEM') = (service IS NOT NULL)
    ),
    CONSTRAINT bank_balance_difference_change_resolves_with_evidence CHECK (
        action <> 'RESOLVE' OR reference IS NOT NULL
    )
);

CREATE INDEX bank_balance_difference_change_of_difference
    ON bank_balance_difference_change (difference_id, change_id);

CREATE FUNCTION bank_balance_difference_change_is_kept() RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'a change of a bank balance difference is kept as it was written';
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER bank_balance_difference_change_is_kept
    BEFORE UPDATE OR DELETE ON bank_balance_difference_change
    FOR EACH ROW EXECUTE FUNCTION bank_balance_difference_change_is_kept();

CREATE FUNCTION bank_balance_difference_keeps_its_facts() RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'a bank balance difference is never deleted';
    END IF;
    IF OLD.state = 'RESOLVED' THEN
        RAISE EXCEPTION 'a resolved bank balance difference does not change';
    END IF;
    IF NEW.day <> OLD.day OR NEW.amount <> OLD.amount OR NEW.found_at <> OLD.found_at THEN
        RAISE EXCEPTION 'what a bank balance difference found does not change';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER bank_balance_difference_keeps_its_facts
    BEFORE UPDATE OR DELETE ON bank_balance_difference
    FOR EACH ROW EXECUTE FUNCTION bank_balance_difference_keeps_its_facts();

CREATE FUNCTION bank_balance_comparison_is_kept() RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'a comparison of the bank balance is never deleted';
    END IF;
    IF OLD.compared_at IS NOT NULL THEN
        RAISE EXCEPTION 'a finished comparison of the bank balance does not change';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER bank_balance_comparison_is_kept
    BEFORE UPDATE OR DELETE ON bank_balance_comparison
    FOR EACH ROW EXECUTE FUNCTION bank_balance_comparison_is_kept();
