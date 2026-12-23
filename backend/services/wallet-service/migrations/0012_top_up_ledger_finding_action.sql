CREATE TABLE top_up_ledger_finding_action (
    action_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    finding_id bigint NOT NULL REFERENCES top_up_ledger_finding,
    action text NOT NULL CHECK (action IN ('ACCEPT', 'WITHDRAW')),
    staff text NOT NULL CHECK (length(staff) BETWEEN 1 AND 200),
    reason_code text NOT NULL CHECK (length(reason_code) BETWEEN 1 AND 64),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 1000),
    reference text CHECK (length(reference) BETWEEN 1 AND 200),
    wallet_service text CHECK (length(wallet_service) < 2000),
    ledger text CHECK (length(ledger) < 4000),
    acted_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT top_up_ledger_finding_action_accepted_with_evidence
        CHECK (action <> 'ACCEPT' OR reference IS NOT NULL),
    CONSTRAINT top_up_ledger_finding_action_withdrawn_without_what_was_shown
        CHECK (action <> 'WITHDRAW' OR (wallet_service IS NULL AND ledger IS NULL))
);

CREATE INDEX top_up_ledger_finding_action_of_finding ON top_up_ledger_finding_action (finding_id, action_id);

CREATE INDEX top_up_ledger_finding_open_by_id ON top_up_ledger_finding (finding_id) WHERE cleared_at IS NULL;

ALTER TABLE top_up_ledger_finding
    ADD COLUMN ledger_walked_whole text CHECK (length(ledger_walked_whole) <= 4000),
    ADD CONSTRAINT top_up_ledger_finding_walked_whole_of_an_entry_alone
        CHECK (ledger_walked_whole IS NULL OR kind = 'ENTRY_WITHOUT_A_TOP_UP');
