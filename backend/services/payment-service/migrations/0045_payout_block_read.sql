CREATE TABLE payout_control_read (
    one boolean PRIMARY KEY DEFAULT true CHECK (one),
    incarnation text,
    revision bigint NOT NULL DEFAULT 0,
    read_at timestamptz
);

INSERT INTO payout_control_read DEFAULT VALUES;

CREATE TABLE payout_block_read (
    block_id bigint PRIMARY KEY,
    merchant_number bigint NOT NULL,
    cause text NOT NULL,
    opened_at timestamptz NOT NULL
);

CREATE INDEX payout_block_read_merchant ON payout_block_read (merchant_number);

ALTER TABLE payout_authority_change
    DROP CONSTRAINT payout_authority_change_change_check,
    ADD CONSTRAINT payout_authority_change_change_check CHECK (change IN (
        'PAUSED', 'RESUMED', 'HELD', 'HOLD_RELEASED', 'PERMITS_RETIRED',
        'ACTIVATION_REFUSED', 'FINALIZED', 'INCARNATION_ADOPTED'
    ));
