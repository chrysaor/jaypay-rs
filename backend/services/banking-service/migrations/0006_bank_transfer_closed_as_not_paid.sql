ALTER TABLE bank_transfer ADD COLUMN closed_as_not_paid_at timestamp(6) with time zone;
ALTER TABLE pretend_bank_received_transfer ADD COLUMN cancelled boolean NOT NULL DEFAULT false;
ALTER TABLE pretend_bank_received_transfer ADD COLUMN answers_cancel boolean NOT NULL DEFAULT true;
