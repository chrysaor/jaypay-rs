SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_preparation
    ADD COLUMN batch_source text CHECK (batch_source IN ('QUOTE', 'RAISE', 'HANDOVER'));
