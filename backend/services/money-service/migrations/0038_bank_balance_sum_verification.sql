CREATE TABLE bank_balance_sum_verification (
    verification_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    comparison_id bigint NOT NULL REFERENCES bank_balance_comparison,
    summed_until timestamptz NOT NULL,
    held_summed_by_suspense boolean NOT NULL,
    state text NOT NULL CHECK (state IN ('VERIFIED', 'SUM_MISMATCH', 'VERIFICATION_FAILED')),
    openings_kept bigint NOT NULL,
    remittances_kept bigint NOT NULL,
    payouts_kept bigint NOT NULL,
    other_kept bigint NOT NULL,
    recharges_held_kept bigint NOT NULL,
    openings_counted bigint,
    remittances_counted bigint,
    payouts_counted bigint,
    other_counted bigint,
    recharges_held_counted bigint,
    entries_counted bigint,
    lines_counted bigint,
    failure text CHECK (length(failure) BETWEEN 1 AND 1000),
    started_at timestamptz NOT NULL,
    ended_at timestamptz NOT NULL,
    CONSTRAINT bank_balance_sum_verification_ends_after_it_starts CHECK (ended_at >= started_at),
    CONSTRAINT bank_balance_sum_verification_counted_unless_it_failed CHECK (
        (state = 'VERIFICATION_FAILED') = (failure IS NOT NULL)
        AND (state = 'VERIFICATION_FAILED') = (openings_counted IS NULL)
        AND (state = 'VERIFICATION_FAILED') = (remittances_counted IS NULL)
        AND (state = 'VERIFICATION_FAILED') = (payouts_counted IS NULL)
        AND (state = 'VERIFICATION_FAILED') = (other_counted IS NULL)
        AND (state = 'VERIFICATION_FAILED') = (recharges_held_counted IS NULL)
        AND (state = 'VERIFICATION_FAILED') = (entries_counted IS NULL)
        AND (state = 'VERIFICATION_FAILED') = (lines_counted IS NULL)
    ),
    CONSTRAINT bank_balance_sum_verification_verified_when_the_sums_are_equal CHECK (
        state = 'VERIFICATION_FAILED'
        OR (state = 'VERIFIED') = (
            openings_kept = openings_counted
            AND remittances_kept = remittances_counted
            AND payouts_kept = payouts_counted
            AND other_kept = other_counted
            AND recharges_held_kept = recharges_held_counted
        )
    )
);

CREATE INDEX bank_balance_sum_verification_of_comparison
    ON bank_balance_sum_verification (comparison_id, verification_id);

CREATE INDEX bank_balance_sum_verification_verified
    ON bank_balance_sum_verification (started_at) WHERE state = 'VERIFIED';
