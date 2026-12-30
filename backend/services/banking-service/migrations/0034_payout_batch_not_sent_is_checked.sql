SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_delivery
    VALIDATE CONSTRAINT payout_batch_delivery_kind_check,
    VALIDATE CONSTRAINT payout_batch_delivery_names_what_the_bank_booked;
