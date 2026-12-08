ALTER TABLE payment ADD COLUMN payout_owed bigint;
ALTER TABLE payment ADD COLUMN payout_offset bigint;
ALTER TABLE payment ADD CONSTRAINT payment_payout_keeps_back_within_what_it_owes CHECK (
    payout_offset IS NULL OR (payout_owed IS NOT NULL AND payout_offset >= 0 AND payout_offset <= payout_owed)
);

ALTER TABLE refund ADD COLUMN after_payout boolean NOT NULL DEFAULT false;
CREATE INDEX refund_after_payout_of_merchant ON refund (merchant_id, refund_status) WHERE after_payout;

ALTER TABLE merchant ADD COLUMN negative_balance_since timestamptz;
