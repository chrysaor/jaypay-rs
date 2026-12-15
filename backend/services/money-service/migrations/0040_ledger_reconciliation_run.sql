CREATE TABLE ledger_reconciliation_run (
    run_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    reason text NOT NULL CHECK (reason IN ('SCHEDULED', 'ON_DEMAND')),
    slot timestamptz,
    algorithm_version integer NOT NULL CHECK (algorithm_version > 0),
    instance text NOT NULL CHECK (length(instance) BETWEEN 1 AND 200),
    outcome text NOT NULL CHECK (outcome IN ('RUNNING', 'COMPLETED', 'FAILED', 'TIMED_OUT', 'ABANDONED')),
    result text CHECK (result IN ('PASS', 'MISMATCH', 'INCOMPLETE', 'NOT_APPLICABLE')),
    started_at timestamptz NOT NULL,
    deadline_at timestamptz NOT NULL,
    read_at timestamptz,
    snapshot_xmin bigint,
    ended_at timestamptz,
    entries_counted bigint CHECK (entries_counted >= 0),
    lines_counted bigint CHECK (lines_counted >= 0),
    wallet_balances numeric,
    bank_claims numeric,
    failure text CHECK (length(failure) BETWEEN 1 AND 1000),
    CONSTRAINT ledger_reconciliation_run_slot_when_scheduled
        CHECK ((reason = 'SCHEDULED') = (slot IS NOT NULL)),
    CONSTRAINT ledger_reconciliation_run_deadline_after_its_start
        CHECK (deadline_at > started_at),
    CONSTRAINT ledger_reconciliation_run_ends_after_it_starts
        CHECK (ended_at IS NULL OR ended_at >= started_at),
    CONSTRAINT ledger_reconciliation_run_ended_unless_running CHECK (
        (outcome = 'RUNNING') = (ended_at IS NULL)
        AND (outcome = 'RUNNING') = (result IS NULL)
    ),
    CONSTRAINT ledger_reconciliation_run_judged_only_when_completed CHECK (
        outcome = 'RUNNING'
        OR (outcome = 'COMPLETED') = (result IN ('PASS', 'MISMATCH', 'NOT_APPLICABLE'))
    ),
    CONSTRAINT ledger_reconciliation_run_read_when_completed CHECK (
        (outcome = 'COMPLETED') = (
            read_at IS NOT NULL AND snapshot_xmin IS NOT NULL AND entries_counted IS NOT NULL
            AND lines_counted IS NOT NULL AND wallet_balances IS NOT NULL AND bank_claims IS NOT NULL
        )
    ),
    CONSTRAINT ledger_reconciliation_run_failure_when_not_read CHECK (
        (outcome IN ('FAILED', 'TIMED_OUT', 'ABANDONED')) = (failure IS NOT NULL)
    )
);

CREATE UNIQUE INDEX ledger_reconciliation_run_one_per_slot
    ON ledger_reconciliation_run (slot) WHERE reason = 'SCHEDULED';

CREATE INDEX ledger_reconciliation_run_running
    ON ledger_reconciliation_run (deadline_at) WHERE outcome = 'RUNNING';

CREATE INDEX ledger_reconciliation_run_completed
    ON ledger_reconciliation_run (read_at DESC, run_id DESC) WHERE outcome = 'COMPLETED';

CREATE TABLE ledger_reconciliation_finding (
    run_id bigint NOT NULL REFERENCES ledger_reconciliation_run,
    invariant text NOT NULL CHECK (invariant IN (
        'DIFFERENCE_NOT_ZERO', 'UNBALANCED_ENTRY', 'WALLET_DIFFERS',
        'ACCOUNT_BALANCE_DIFFERS', 'RESERVED_DIFFERS', 'BANK_CLAIMS_DIFFER'
    )),
    currency text NOT NULL CHECK (currency ~ '^([A-Z]{3})?$'),
    gating boolean NOT NULL,
    counted bigint NOT NULL CHECK (counted > 0),
    amount numeric,
    sample text[] NOT NULL CHECK (cardinality(sample) <= 50),
    PRIMARY KEY (run_id, invariant, currency)
);

CREATE TABLE ledger_reconciliation_total (
    run_id bigint NOT NULL REFERENCES ledger_reconciliation_run,
    account_type text NOT NULL CHECK (length(account_type) BETWEEN 1 AND 100),
    currency text NOT NULL CHECK (currency ~ '^[A-Z]{3}$'),
    total numeric NOT NULL,
    lines bigint NOT NULL CHECK (lines > 0),
    open_items bigint NOT NULL CHECK (open_items >= 0),
    oldest_item_age_seconds bigint CHECK (oldest_item_age_seconds >= 0),
    PRIMARY KEY (run_id, account_type, currency)
);
