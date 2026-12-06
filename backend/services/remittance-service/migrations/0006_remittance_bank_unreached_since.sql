ALTER TABLE remittance ADD COLUMN bank_unreached_since timestamp(6) with time zone;

UPDATE remittance SET bank_unreached_since = bank_answered_at
 WHERE remittance_status = 'TRANSFERRING'
   AND bank_answer IN ('BEING_SENT', 'BANK_DID_NOT_ANSWER', 'BANKING_DID_NOT_ANSWER');
