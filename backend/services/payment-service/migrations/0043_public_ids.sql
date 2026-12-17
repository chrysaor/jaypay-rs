ALTER TABLE payment ADD COLUMN public_id uuid;
ALTER TABLE refund ADD COLUMN public_id uuid;
ALTER TABLE payout ADD COLUMN public_id uuid;
