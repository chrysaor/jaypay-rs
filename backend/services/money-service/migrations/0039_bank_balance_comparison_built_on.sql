ALTER TABLE bank_balance_comparison
    ADD COLUMN built_on_comparison_id bigint REFERENCES bank_balance_comparison,
    ADD COLUMN built_on_sums_state text CHECK (
        built_on_sums_state IN ('VERIFIED', 'UNVERIFIED', 'VERIFICATION_FAILED', 'SUM_MISMATCH')
    ),
    ADD COLUMN built_on_verification_id bigint REFERENCES bank_balance_sum_verification,
    ADD CONSTRAINT bank_balance_comparison_built_on_sums_with_their_state CHECK (
        (built_on_comparison_id IS NULL) = (built_on_sums_state IS NULL)
        AND (built_on_verification_id IS NULL)
            = (built_on_sums_state IS NULL OR built_on_sums_state = 'UNVERIFIED')
    );
