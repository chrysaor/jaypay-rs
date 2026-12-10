ALTER TABLE bank_claim ALTER COLUMN refund_request_id DROP NOT NULL;
ALTER TABLE bank_claim ALTER COLUMN membership_id DROP NOT NULL;
ALTER TABLE bank_claim ADD COLUMN kind text NOT NULL DEFAULT 'REFUND_AHEAD_OF_BANK'
    CHECK (kind IN ('REFUND_AHEAD_OF_BANK', 'PAYOUT_PAID_TWICE'));
ALTER TABLE bank_claim ADD COLUMN merchant_id varchar(255);
ALTER TABLE bank_claim ADD COLUMN payment_id varchar(255);
ALTER TABLE bank_claim ADD COLUMN recovered_at timestamptz;
ALTER TABLE bank_claim DROP CONSTRAINT bank_claim_status_check;
ALTER TABLE bank_claim ADD CONSTRAINT bank_claim_status_check
    CHECK (status IN ('OPEN', 'SETTLED', 'RECOVERABLE', 'RECOVERED'));
