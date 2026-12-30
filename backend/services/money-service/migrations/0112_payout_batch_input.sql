SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_batch_input (
    payment_id bigint PRIMARY KEY REFERENCES payout_obligation (payment_id),
    merchant_id bigint NOT NULL,
    batch_order bigint NOT NULL,
    listed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT payout_batch_input_has_one_place_in_the_order_of_its_merchant
        UNIQUE (merchant_id, batch_order)
);

INSERT INTO payout_batch_input (payment_id, merchant_id, batch_order)
SELECT payment_id, merchant_id, batch_order FROM payout_obligation WHERE for_batch;

GRANT SELECT, INSERT ON payout_batch_input TO money_service;
