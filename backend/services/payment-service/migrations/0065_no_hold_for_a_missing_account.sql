SET LOCAL lock_timeout = '5s';

UPDATE payment
SET settlement_hold = NULL, settlement_held_at = NULL
WHERE settlement_hold IN ('NO_BANK_ACCOUNT', 'BANK_ACCOUNT_NOT_VALID');
