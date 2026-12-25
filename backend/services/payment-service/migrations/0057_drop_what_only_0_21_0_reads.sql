SET LOCAL lock_timeout = '5s';

DROP TRIGGER payment_takes_the_order_of_its_session ON payment;

DROP FUNCTION payment_takes_the_order_of_its_session();

DROP TABLE payout_handover_receipt;
