SET LOCAL lock_timeout = '5s';

ALTER TABLE payment_ledger_finding ADD COLUMN ledger_merchant bigint;
