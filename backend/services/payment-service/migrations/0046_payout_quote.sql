ALTER TABLE payment ADD COLUMN payout_quote bigint NOT NULL DEFAULT 0;
ALTER TABLE payment ADD COLUMN payout_fee bigint;
ALTER TABLE payment ADD COLUMN payout_posted_at timestamptz;
ALTER TABLE payment ADD COLUMN payout_stale_owed bigint;
