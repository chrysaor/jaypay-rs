ALTER TABLE payment ADD COLUMN close_requested_at timestamptz;
CREATE INDEX payment_close_requested ON payment (payment_id) WHERE close_requested_at IS NOT NULL;
