SET LOCAL lock_timeout = '5s';

ALTER TABLE payment_ledger_finding ADD COLUMN ledger_merchant bigint;

UPDATE payment_ledger_finding
SET ledger_merchant = substring(ledger FROM '^KEPT, merchant ([0-9]{1,18}),')::bigint
WHERE cleared_at IS NULL
  AND kind IN ('PAYOUT_WITHOUT_AN_ENTRY', 'ENTRY_OF_A_PAYOUT_NOT_MADE', 'PAYOUT_DIFFERS');
