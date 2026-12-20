ALTER TABLE refund ADD COLUMN line_mode text CHECK (line_mode IN ('LEGACY', 'LEDGER'));
ALTER TABLE refund ADD COLUMN asked_after_payout boolean;
ALTER TABLE refund ADD CONSTRAINT refund_line_mode_has_its_hint CHECK ((line_mode IS NULL) = (asked_after_payout IS NULL));

CREATE TABLE refund_line_authority (
    only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    mode text NOT NULL CHECK (mode IN ('LEGACY', 'LEDGER')),
    activated_at timestamptz,
    CONSTRAINT refund_line_authority_of_the_ledger_has_its_time CHECK ((mode = 'LEDGER') = (activated_at IS NOT NULL))
);

INSERT INTO refund_line_authority (mode) VALUES ('LEGACY');
