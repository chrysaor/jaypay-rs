ALTER TABLE payment ADD COLUMN order_id varchar(64);

UPDATE payment SET order_id = checkout_session.order_id FROM checkout_session
WHERE checkout_session.session_id = payment.request_id
  AND checkout_session.merchant_id = payment.franchise_id
  AND checkout_session.amount = payment.request_price;

CREATE UNIQUE INDEX payment_of_order ON payment (franchise_id, order_id) WHERE order_id IS NOT NULL;
