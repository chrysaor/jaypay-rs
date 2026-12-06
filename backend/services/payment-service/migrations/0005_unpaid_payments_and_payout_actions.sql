ALTER TABLE payment ADD COLUMN settlement_hold varchar(64);
ALTER TABLE payment ADD COLUMN settlement_held_at timestamptz;

CREATE INDEX payment_paid ON payment (payment_id) WHERE payment_status = 'PAID';

CREATE INDEX payout_status_and_id ON payout (payout_status, payout_id);

ALTER TABLE review_action ADD COLUMN payout_id bigint;
