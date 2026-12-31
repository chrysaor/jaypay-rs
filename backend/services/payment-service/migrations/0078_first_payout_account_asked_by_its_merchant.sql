SET LOCAL lock_timeout = '5s';

ALTER TABLE first_payout_account
    ADD COLUMN merchant_asks_open bigint NOT NULL DEFAULT 0 CHECK (merchant_asks_open >= 0),
    ADD COLUMN merchant_asked_at timestamptz,
    ADD CONSTRAINT first_payout_account_asked_by_its_merchant_while_refused
        CHECK (merchant_asks_open = 0
            OR (outcome IS NOT DISTINCT FROM 'REFUSED' AND merchant_asked_at IS NOT NULL));

CREATE INDEX first_payout_account_to_confirm ON first_payout_account (merchant_id) WHERE merchant_asks_open > 0;
