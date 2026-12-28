SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_obligation ADD COLUMN for_batch boolean NOT NULL DEFAULT false;

CREATE TABLE payout_batch (
    batch_id uuid PRIMARY KEY,
    merchant_id bigint NOT NULL CHECK (merchant_id > 0),
    currency text NOT NULL CHECK (currency = 'KRW'),
    payout_day date NOT NULL,
    amount bigint NOT NULL CHECK (amount > 0),
    payments bigint NOT NULL CHECK (payments > 0),
    made_at timestamptz NOT NULL DEFAULT now(),
    closed_at timestamptz,
    closed_as text CHECK (closed_as IN ('MOVED', 'REFUSED', 'CANCELLED')),
    of_the_account boolean,
    UNIQUE (merchant_id, payout_day),
    CONSTRAINT payout_batch_closed_whole CHECK ((closed_at IS NULL) = (closed_as IS NULL)),
    CONSTRAINT payout_batch_refused_with_its_cause
        CHECK ((closed_as IS NOT DISTINCT FROM 'REFUSED') = (of_the_account IS NOT NULL))
);

CREATE UNIQUE INDEX payout_batch_one_open_of_a_merchant ON payout_batch (merchant_id) WHERE closed_at IS NULL;

CREATE TABLE payout_batch_item (
    batch_id uuid NOT NULL REFERENCES payout_batch,
    payment_id bigint NOT NULL REFERENCES payout_obligation,
    sent bigint NOT NULL CHECK (sent > 0),
    released_at timestamptz,
    PRIMARY KEY (batch_id, payment_id)
);

CREATE UNIQUE INDEX payout_batch_item_one_batch_of_a_payment ON payout_batch_item (payment_id)
    WHERE released_at IS NULL;

CREATE TABLE payout_batch_reservation (
    batch_id uuid PRIMARY KEY REFERENCES payout_batch,
    attempt_key text NOT NULL UNIQUE,
    account_id bigint NOT NULL CHECK (account_id > 0),
    amount bigint NOT NULL CHECK (amount > 0),
    incarnation uuid NOT NULL,
    control_revision bigint NOT NULL CHECK (control_revision > 0),
    round_id bigint NOT NULL CHECK (round_id > 0),
    recorded_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT payout_batch_reservation_named_by_its_batch CHECK (attempt_key = 'payout-batch-' || batch_id::text)
);

CREATE TABLE payout_batch_wait (
    merchant_id bigint PRIMARY KEY CHECK (merchant_id > 0),
    reason text NOT NULL CHECK (reason IN (
        'OF_ANOTHER_INCARNATION', 'NEW_ACCOUNT_NEEDED', 'OWES_MORE', 'LIMIT_NOT_APPROVED', 'OVER_THE_MAXIMUM'
    )),
    since timestamptz NOT NULL,
    amount bigint NOT NULL CHECK (amount >= 0)
);

CREATE TABLE payout_usage (
    currency text PRIMARY KEY CHECK (currency = 'KRW'),
    incarnation uuid NOT NULL,
    round_id bigint NOT NULL CHECK (round_id > 0),
    round_amount bigint NOT NULL CHECK (round_amount >= 0),
    unresolved_amount bigint NOT NULL CHECK (unresolved_amount >= 0)
);

CREATE TABLE payout_total_limit (
    currency text PRIMARY KEY CHECK (currency = 'KRW'),
    round_amount bigint NOT NULL CHECK (round_amount >= 0),
    unresolved_amount bigint NOT NULL CHECK (unresolved_amount >= 0)
);

CREATE TABLE payout_merchant_limit (
    currency text NOT NULL CHECK (currency = 'KRW'),
    merchant_id bigint CHECK (merchant_id > 0),
    maximum bigint NOT NULL CHECK (maximum >= 0),
    UNIQUE NULLS NOT DISTINCT (currency, merchant_id)
);

GRANT SELECT, INSERT ON payout_batch, payout_batch_item, payout_batch_reservation TO money_service;
GRANT SELECT, INSERT, UPDATE, DELETE ON payout_batch_wait TO money_service;
GRANT SELECT ON payout_usage, payout_total_limit, payout_merchant_limit TO money_service;
GRANT UPDATE (round_id, round_amount, unresolved_amount) ON payout_usage TO money_service;
