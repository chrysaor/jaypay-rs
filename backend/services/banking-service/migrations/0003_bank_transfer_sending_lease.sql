ALTER TABLE bank_transfer ADD COLUMN sending_until timestamp(6) with time zone;
ALTER TABLE bank_transfer ADD COLUMN asked_at timestamp(6) with time zone;
ALTER TABLE bank_transfer ADD COLUMN asks integer NOT NULL DEFAULT 0;
