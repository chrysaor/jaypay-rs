ALTER TABLE payout ADD COLUMN closed_without_the_bank boolean NOT NULL DEFAULT false;
ALTER TABLE payout ADD COLUMN bank_answered_after_close_at timestamptz;
ALTER TABLE review_action ADD COLUMN outcome text;
