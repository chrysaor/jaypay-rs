SET LOCAL lock_timeout = '5s';

CREATE TABLE merchant_bank_account (
    account_id bigint PRIMARY KEY DEFAULT nextval('registered_bank_account_seq'),
    merchant_id bigint NOT NULL CHECK (merchant_id > 0),
    bank_code text NOT NULL CHECK (bank_code ~ '^[0-9]{3}$'),
    account_number text NOT NULL CHECK (length(account_number) BETWEEN 1 AND 64),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT merchant_bank_account_one_row_for_one_account
        UNIQUE (merchant_id, bank_code, account_number),
    CONSTRAINT merchant_bank_account_of_its_merchant UNIQUE (merchant_id, account_id)
);

CREATE TABLE payout_designation (
    merchant_id bigint NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    account_id bigint NOT NULL,
    holder_business_number text NOT NULL CHECK (holder_business_number ~ '^[0-9]{10}$'),
    source text NOT NULL CHECK (source IN ('ADMISSION', 'SEED', 'MERCHANT')),
    actor text NOT NULL CHECK (length(btrim(actor)) BETWEEN 1 AND 200),
    designated_at timestamptz NOT NULL,
    eligible_at timestamptz NOT NULL,
    PRIMARY KEY (merchant_id, revision),
    CONSTRAINT payout_designation_names_an_account_of_its_merchant
        FOREIGN KEY (merchant_id, account_id) REFERENCES merchant_bank_account (merchant_id, account_id),
    CONSTRAINT payout_designation_waits CHECK (eligible_at > designated_at)
);
