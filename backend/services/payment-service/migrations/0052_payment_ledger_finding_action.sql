CREATE TABLE payment_ledger_finding_action (
    action_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    finding_id bigint NOT NULL REFERENCES payment_ledger_finding,
    action text NOT NULL CHECK (action IN ('ACCEPT', 'WITHDRAW')),
    staff text NOT NULL CHECK (length(staff) BETWEEN 1 AND 200),
    reason_code text NOT NULL CHECK (length(reason_code) BETWEEN 1 AND 64),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 1000),
    reference text CHECK (length(reference) BETWEEN 1 AND 200),
    payment_service text CHECK (length(payment_service) <= 2000),
    ledger text CHECK (length(ledger) < 4000),
    acted_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT payment_ledger_finding_action_accepted_with_evidence
        CHECK (action <> 'ACCEPT' OR reference IS NOT NULL),
    CONSTRAINT payment_ledger_finding_action_accepts_what_both_sides_showed
        CHECK ((action = 'ACCEPT') = (payment_service IS NOT NULL) AND (action = 'ACCEPT') = (ledger IS NOT NULL))
);

CREATE INDEX payment_ledger_finding_action_of_finding ON payment_ledger_finding_action (finding_id, action_id);

CREATE INDEX payment_ledger_finding_open_by_id ON payment_ledger_finding (finding_id) WHERE cleared_at IS NULL;
