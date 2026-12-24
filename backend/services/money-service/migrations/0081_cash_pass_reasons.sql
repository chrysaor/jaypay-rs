UPDATE cash_pass SET incomplete_reason = 'CHAIN_NOT_VERIFIED' WHERE incomplete_reason = 'FINAL_DAY_CORRECTED';

ALTER TABLE cash_pass
    DROP CONSTRAINT cash_pass_incomplete_reason_check,
    ADD CONSTRAINT cash_pass_incomplete_reason_check CHECK (incomplete_reason IN (
        'BANKING_DID_NOT_ANSWER', 'LIST_IS_STALE', 'STATEMENT_NOT_KEPT', 'CHAIN_NOT_VERIFIED',
        'NO_ANCHOR', 'STORE_FAILED', 'BANK_DISAGREES', 'DAY_NOT_LISTED',
        'STATEMENT_TOO_LARGE', 'START_NOT_THE_LEDGER', 'LEDGER_WENT_BACK'
    ));
