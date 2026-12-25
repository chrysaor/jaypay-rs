SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_movement_delivery
    ADD COLUMN return_number bigint CHECK (return_number > 0 AND return_number <> transaction_number),
    ADD COLUMN return_acknowledged_at timestamptz,
    ADD CHECK (return_number IS NULL OR acknowledged_at IS NOT NULL),
    ADD CHECK (return_acknowledged_at IS NULL OR return_number IS NOT NULL);
