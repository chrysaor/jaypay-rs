ALTER TABLE payment_refund ADD COLUMN asked_after_payout boolean;

CREATE TABLE refund_line_unproven (
    entry_key varchar(255) PRIMARY KEY,
    payment_id bigint NOT NULL,
    reason text NOT NULL CHECK (reason IN (
        'KEY_NOT_OF_A_PAYMENT', 'NO_DEBIT_UNDER_THE_PAYMENT', 'DEBIT_DOES_NOT_BACK_THE_PAYOUT',
        'COMMAND_RECORDED_OTHERWISE', 'DEBIT_OF_ANOTHER_OBLIGATION', 'ENTRY_NOT_A_PAYOUT'
    )),
    seen_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE refund_line_authority (
    only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    by_ledger_since timestamptz
);

INSERT INTO refund_line_authority DEFAULT VALUES;
