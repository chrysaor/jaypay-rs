CREATE TABLE remittance_ledger_to_compare (
    remittance_id uuid PRIMARY KEY,
    listed_at timestamptz NOT NULL DEFAULT now()
);

INSERT INTO remittance_ledger_to_compare (remittance_id)
SELECT remittance_id FROM remittance
WHERE remittance_status NOT IN ('COMPLETED', 'FAILED', 'REFUNDED', 'REFUND_CLOSED')
   OR (remittance_status = 'REFUNDED'
       AND remittance_type = 'BANK_ACCOUNT'
       AND refunded_by_request_id IS NULL
       AND EXISTS (SELECT 1 FROM review_action closed
                   WHERE closed.remittance_id = remittance.remittance_id
                     AND closed.action = 'CLOSE_AS_NOT_PAID'
                     AND closed.outcome = 'CLOSED_WITHOUT_THE_BANK')
       AND (bank_claim_answered_at IS NULL
            OR (paid_after_refund
                AND NOT EXISTS (SELECT 1 FROM review_action acknowledged
                                WHERE acknowledged.remittance_id = remittance.remittance_id
                                  AND acknowledged.action = 'ACKNOWLEDGE_REFUNDED_BUT_PAID'))));
