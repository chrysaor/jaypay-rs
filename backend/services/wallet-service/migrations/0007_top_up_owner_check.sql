CREATE TABLE top_up_owner_check (
    request_id text PRIMARY KEY,
    verdict text NOT NULL CHECK (verdict IN ('NOT_KNOWN', 'KEPT_BY_THE_LEDGER', 'NOT_MOVED', 'NO_TRANSFER', 'KEPT_BY_MONEY_SERVICE', 'RUN_BY_MONEY_SERVICE', 'BY_NOBODY')),
    moved_amount bigint,
    checked_at timestamptz,
    failure text,
    failed_at timestamptz,
    CHECK ((verdict = 'NOT_KNOWN') = (checked_at IS NULL)),
    CHECK ((verdict IN ('KEPT_BY_MONEY_SERVICE', 'RUN_BY_MONEY_SERVICE', 'BY_NOBODY')) = (moved_amount IS NOT NULL)),
    CHECK ((failure IS NULL) = (failed_at IS NULL))
);

CREATE INDEX top_up_owner_check_not_settled ON top_up_owner_check (verdict)
    WHERE verdict IN ('NOT_KNOWN', 'NO_TRANSFER', 'RUN_BY_MONEY_SERVICE', 'BY_NOBODY');
