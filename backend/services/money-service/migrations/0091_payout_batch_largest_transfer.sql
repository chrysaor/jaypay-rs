SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_merchant_limit
    ADD CONSTRAINT payout_merchant_limit_within_one_transfer CHECK (maximum <= 100000000000);

ALTER TABLE payout_batch_limit_request
    ADD CONSTRAINT payout_batch_limit_request_within_one_transfer
        CHECK (scope = 'TOTAL' OR limits[1] <= 100000000000);
