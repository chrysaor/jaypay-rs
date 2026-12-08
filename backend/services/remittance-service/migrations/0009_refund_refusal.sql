ALTER TABLE remittance ADD COLUMN refund_refusal text;
ALTER TABLE remittance ADD COLUMN refund_refused_at timestamptz;
ALTER TABLE remittance ADD COLUMN refunded_by_request_id text;
