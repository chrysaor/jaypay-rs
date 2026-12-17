ALTER TABLE ledger_reconciliation_finding
    DROP CONSTRAINT ledger_reconciliation_finding_invariant_check,
    ADD CONSTRAINT ledger_reconciliation_finding_invariant_check CHECK (invariant IN (
        'DIFFERENCE_NOT_ZERO', 'UNBALANCED_ENTRY', 'WALLET_DIFFERS',
        'ACCOUNT_BALANCE_DIFFERS', 'RESERVED_DIFFERS', 'BANK_CLAIMS_DIFFER',
        'JOURNAL_NOT_ZERO', 'EMPTY_ENTRY', 'UNKNOWN_ACCOUNT_TYPE'
    )) NOT VALID;
