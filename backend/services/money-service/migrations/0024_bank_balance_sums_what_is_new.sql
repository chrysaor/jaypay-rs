CREATE INDEX ledger_entry_recorded_at ON ledger_entry (recorded_at);

CREATE INDEX wallet_change_requested_at ON wallet_change (requested_at);

ALTER TABLE bank_balance_comparison
    ADD COLUMN summed_until timestamptz,
    ADD COLUMN openings_summed bigint,
    ADD COLUMN remittances_summed bigint,
    ADD COLUMN payouts_summed bigint,
    ADD COLUMN other_summed bigint,
    ADD COLUMN recharges_held_summed bigint,
    ADD CONSTRAINT bank_balance_comparison_summed_with_its_sums CHECK (
        (summed_until IS NULL) = (openings_summed IS NULL)
        AND (summed_until IS NULL) = (remittances_summed IS NULL)
        AND (summed_until IS NULL) = (payouts_summed IS NULL)
        AND (summed_until IS NULL) = (other_summed IS NULL)
        AND (summed_until IS NULL) = (recharges_held_summed IS NULL)
        AND (summed_until IS NULL OR compared_at IS NOT NULL)
    ),
    DROP CONSTRAINT bank_balance_comparison_outcome_check,
    ADD CONSTRAINT bank_balance_comparison_outcome_check CHECK (outcome IN (
        'STATEMENT_NOT_RECONCILED', 'BANKING_DID_NOT_ANSWER', 'LEDGER_NOT_READ', 'AGREES', 'EXPLAINED',
        'DIFFERENCE_FOUND'
    ));
