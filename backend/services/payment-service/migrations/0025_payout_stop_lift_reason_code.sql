ALTER TABLE payout_stop ADD COLUMN lift_reason_code text;
ALTER TABLE payout_stop ADD COLUMN lift_reference text;

ALTER TABLE payout_stop ADD CONSTRAINT payout_stop_lift_reason_code_known
    CHECK (
        lift_reason_code IS NULL
        OR (lifted_at IS NOT NULL
            AND lift_reason_code IN ('SYSTEM_FAULT', 'CONFIRMED_WITH_THE_OTHER_SIDE', 'CUSTOMER_REQUEST', 'OTHER'))
    );

ALTER TABLE payout_stop ADD CONSTRAINT payout_stop_lift_reference_with_its_lift
    CHECK (lift_reference IS NULL OR lifted_at IS NOT NULL);
