ALTER TABLE payout ADD COLUMN refusal_code text;
ALTER TABLE payout ADD COLUMN refusal_message text;
ALTER TABLE payout ADD COLUMN unanswered_since timestamptz;
ALTER TABLE payout ADD COLUMN acknowledged_at timestamptz;
