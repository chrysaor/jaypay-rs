SET LOCAL lock_timeout = '5s';

UPDATE payment
SET settlement_hold = 'NO_BANK_ACCOUNT'
WHERE settlement_hold = 'BANK_ACCOUNT_NOT_VALID';
