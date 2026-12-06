ALTER TABLE bank_transfer ADD COLUMN bank_decision varchar(16);
ALTER TABLE bank_transfer ADD COLUMN money_moved boolean;
ALTER TABLE bank_transfer ADD COLUMN failure_reason varchar(32);
ALTER TABLE bank_transfer ADD COLUMN refusal_code varchar(32);
ALTER TABLE bank_transfer ADD COLUMN refusal_message varchar(255);
ALTER TABLE bank_transfer ADD COLUMN inquired_at timestamp(6) with time zone;
ALTER TABLE bank_transfer ADD COLUMN inquiry_answer varchar(32);
