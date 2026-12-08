CREATE TABLE payment_refund (
    entry_key varchar(255) PRIMARY KEY REFERENCES ledger_entry,
    payment_id bigint NOT NULL,
    refund_id bigint NOT NULL,
    debit_request_id varchar(255) NOT NULL,
    payer_id bigint NOT NULL,
    merchant_id bigint NOT NULL,
    amount bigint NOT NULL CHECK (amount > 0),
    fee bigint NOT NULL CHECK (fee >= 0 AND fee <= amount),
    recorded_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (payment_id, refund_id)
);

CREATE INDEX payment_refund_debit ON payment_refund (debit_request_id);
