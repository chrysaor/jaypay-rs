ALTER TABLE ledger_reconciliation_run
    ADD COLUMN scope text,
    ADD COLUMN merchant_overflow boolean,
    ADD COLUMN merchant_differences bigint;

ALTER TABLE ledger_reconciliation_run
    ADD CONSTRAINT ledger_reconciliation_run_scope_named CHECK (
        scope IN ('CLEAN', 'MERCHANT_ONLY', 'GLOBAL')
    ) NOT VALID,
    ADD CONSTRAINT ledger_reconciliation_run_merchant_differences_counted CHECK (
        merchant_differences >= 0
    ) NOT VALID,
    ADD CONSTRAINT ledger_reconciliation_run_scoped_only_when_completed CHECK (
        outcome = 'COMPLETED'
        OR (scope IS NULL AND merchant_overflow IS NULL AND merchant_differences IS NULL)
    ) NOT VALID,
    ADD CONSTRAINT ledger_reconciliation_run_scoped_from_algorithm_3 CHECK (
        algorithm_version < 3
        OR outcome <> 'COMPLETED'
        OR (scope IS NOT NULL AND merchant_overflow IS NOT NULL AND merchant_differences IS NOT NULL)
    ) NOT VALID,
    ADD CONSTRAINT ledger_reconciliation_run_scope_agrees_with_its_result CHECK (
        scope IS NULL OR (scope = 'CLEAN') = (result IN ('PASS', 'NOT_APPLICABLE'))
    ) NOT VALID,
    ADD CONSTRAINT ledger_reconciliation_run_overflow_is_global CHECK (
        merchant_overflow IS NOT TRUE OR scope = 'GLOBAL'
    ) NOT VALID;

CREATE TABLE ledger_reconciliation_merchant_difference (
    run_id bigint NOT NULL REFERENCES ledger_reconciliation_run,
    merchant_id bigint NOT NULL CHECK (merchant_id > 0),
    currency text NOT NULL CHECK (currency ~ '^[A-Z]{3}$'),
    booked bigint NOT NULL,
    ledger_balance bigint NOT NULL,
    reserved bigint NOT NULL,
    open_holds bigint NOT NULL,
    PRIMARY KEY (run_id, merchant_id, currency)
);
