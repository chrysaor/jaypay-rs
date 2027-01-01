SET LOCAL lock_timeout = '5s';

ALTER TABLE payment
    ADD COLUMN payment_method text NOT NULL DEFAULT 'WALLET',
    ADD COLUMN currency text NOT NULL DEFAULT 'KRW',
    ADD CONSTRAINT payment_method_is_known CHECK (payment_method IN ('WALLET')) NOT VALID,
    ADD CONSTRAINT payment_currency_is_known CHECK (currency IN ('KRW')) NOT VALID;
