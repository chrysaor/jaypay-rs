SET LOCAL lock_timeout = '5s';

ALTER TABLE payment_ledger_finding VALIDATE CONSTRAINT payment_ledger_finding_kind_check;

INSERT INTO payment_ledger_late_payout (payment_id)
SELECT payment_id FROM payment
WHERE payment_status = 'PAID'
  AND (payout_started_at IS NOT NULL
       OR EXISTS (SELECT 1 FROM payout_payment WHERE payout_payment.payment_id = payment.payment_id));
