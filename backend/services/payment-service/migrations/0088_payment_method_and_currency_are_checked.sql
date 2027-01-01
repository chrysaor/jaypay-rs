SET LOCAL lock_timeout = '5s';

ALTER TABLE payment
    VALIDATE CONSTRAINT payment_method_is_known,
    VALIDATE CONSTRAINT payment_currency_is_known;
