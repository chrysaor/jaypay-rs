ALTER TABLE remittance
    ADD COLUMN bank_answer varchar(32),
    ADD COLUMN bank_answered_at timestamp(6) with time zone,
    ADD COLUMN bank_processing_since timestamp(6) with time zone,
    ADD COLUMN bank_refusal_code varchar(32),
    ADD COLUMN bank_refusal_message varchar(255),
    ADD COLUMN bank_answer_mismatch boolean NOT NULL DEFAULT false;
