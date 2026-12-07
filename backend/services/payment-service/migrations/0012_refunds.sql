ALTER TABLE payment ADD COLUMN refunded_amount bigint NOT NULL DEFAULT 0;
ALTER TABLE payment ADD COLUMN refunded_fee bigint NOT NULL DEFAULT 0;
ALTER TABLE payment ADD COLUMN refund_count integer NOT NULL DEFAULT 0;
ALTER TABLE payment ADD COLUMN payout_started_at timestamptz;

ALTER TABLE payment ADD CONSTRAINT payment_refunds_within_the_payment CHECK (
    refunded_amount >= 0 AND refunded_amount <= request_price
    AND refunded_fee >= 0 AND refunded_fee <= fee
    AND refund_count >= 0
);

CREATE TABLE refund (
    refund_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    payment_id bigint NOT NULL REFERENCES payment,
    merchant_id bigint NOT NULL,
    payer_id bigint NOT NULL,
    idempotency_key varchar(255) NOT NULL,
    asked_amount bigint,
    expected_refundable_amount bigint,
    amount bigint NOT NULL CHECK (amount >= 0),
    fee_back bigint NOT NULL CHECK (fee_back >= 0 AND fee_back <= amount),
    merchant_share bigint NOT NULL CHECK (merchant_share = amount - fee_back),
    reason varchar(32) NOT NULL,
    memo text,
    requester_kind varchar(16) NOT NULL,
    requester varchar(255) NOT NULL,
    refund_status varchar(32) NOT NULL,
    refusal_reason varchar(64),
    ledger_entry_key varchar(255),
    requested_at timestamptz NOT NULL,
    concluded_at timestamptz,
    sweep_attempts integer NOT NULL DEFAULT 0,
    last_tried_at timestamptz,
    UNIQUE (merchant_id, idempotency_key)
);

CREATE INDEX refund_of_payment ON refund (payment_id, refund_id);
CREATE INDEX refund_of_merchant ON refund (merchant_id, refund_id);
CREATE INDEX refund_open ON refund (refund_status, refund_id)
    WHERE refund_status IN ('REQUESTED', 'AWAITING_APPROVAL', 'NO_WALLET_TO_RECEIVE');

ALTER TABLE review_action ADD COLUMN refund_id bigint;
