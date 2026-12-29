SET LOCAL lock_timeout = '5s';

CREATE SEQUENCE payout_batch_order;

ALTER TABLE payout_obligation ADD COLUMN batch_order bigint;
ALTER TABLE payout_obligation ADD CONSTRAINT payout_obligation_has_an_order_only_for_a_batch
    CHECK (for_batch = (batch_order IS NOT NULL)) NOT VALID;

CREATE TABLE payout_batch_draft (
    batch_id uuid PRIMARY KEY,
    merchant_id bigint NOT NULL CHECK (merchant_id > 0),
    currency text NOT NULL CHECK (currency = 'KRW'),
    payout_day date NOT NULL,
    day_ends_at timestamptz NOT NULL,
    account_id bigint NOT NULL CHECK (account_id > 0),
    incarnation uuid NOT NULL,
    through_order bigint NOT NULL CHECK (through_order > 0),
    of_payments bigint NOT NULL CHECK (of_payments > 0),
    of_amount bigint NOT NULL CHECK (of_amount > 0),
    passed_order bigint NOT NULL DEFAULT 0 CHECK (passed_order >= 0),
    payments bigint NOT NULL DEFAULT 0 CHECK (payments >= 0),
    amount bigint NOT NULL DEFAULT 0 CHECK (amount >= 0),
    queued_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    served_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    sealed_at timestamptz,
    dropped_at timestamptz,
    dropped_because text CHECK (dropped_because IN (
        'DAY_PASSED', 'BLOCKED', 'HELD_BY_EVIDENCE', 'LAST_BATCH_UNFINISHED', 'OF_ANOTHER_INCARNATION',
        'TOO_MANY_PAYMENTS', 'NEW_ACCOUNT_NEEDED', 'OWES_MORE', 'LIMIT_NOT_APPROVED', 'OVER_THE_MAXIMUM'
    )),
    emptied_at timestamptz,
    stopped_at timestamptz,
    stopped_because text CHECK (stopped_because IN ('PAYMENT_DIFFERS', 'TOTAL_DIFFERS')),
    stopped_at_payment bigint CHECK (stopped_at_payment > 0),
    CONSTRAINT payout_batch_draft_ends_one_way CHECK (num_nonnulls(sealed_at, dropped_at, stopped_at) <= 1),
    CONSTRAINT payout_batch_draft_sealed_whole
        CHECK (sealed_at IS NULL OR (payments = of_payments AND amount = of_amount)),
    CONSTRAINT payout_batch_draft_dropped_with_its_cause CHECK ((dropped_at IS NULL) = (dropped_because IS NULL)),
    CONSTRAINT payout_batch_draft_emptied_once_dropped CHECK (emptied_at IS NULL OR dropped_at IS NOT NULL),
    CONSTRAINT payout_batch_draft_stops_with_its_cause CHECK ((stopped_at IS NULL) = (stopped_because IS NULL)),
    CONSTRAINT payout_batch_draft_names_the_payment_that_differs
        CHECK ((stopped_at_payment IS NOT NULL) = coalesce(stopped_because = 'PAYMENT_DIFFERS', false))
);

CREATE UNIQUE INDEX payout_batch_draft_one_open_of_a_merchant ON payout_batch_draft (merchant_id)
    WHERE sealed_at IS NULL AND emptied_at IS NULL;

ALTER TABLE payout_batch_item
    DROP CONSTRAINT payout_batch_item_batch_id_fkey,
    ADD CONSTRAINT payout_batch_item_batch_id_fkey FOREIGN KEY (batch_id) REFERENCES payout_batch_draft;
ALTER TABLE payout_batch
    ADD CONSTRAINT payout_batch_batch_id_fkey FOREIGN KEY (batch_id) REFERENCES payout_batch_draft;

ALTER TABLE payout_batch_wait DROP CONSTRAINT payout_batch_wait_reason_check;
ALTER TABLE payout_batch_wait ADD CONSTRAINT payout_batch_wait_reason_check CHECK (reason IN (
    'DRAFT_STOPPED', 'HELD_BY_EVIDENCE', 'LAST_BATCH_UNFINISHED', 'OF_ANOTHER_INCARNATION', 'TOO_MANY_PAYMENTS',
    'NEW_ACCOUNT_NEEDED', 'OWES_MORE', 'LIMIT_NOT_APPROVED', 'OVER_THE_MAXIMUM'
));

GRANT USAGE ON SEQUENCE payout_batch_order TO money_service;
GRANT SELECT, INSERT ON payout_batch_draft TO money_service;
GRANT UPDATE (passed_order, payments, amount, served_at, sealed_at, dropped_at, dropped_because, emptied_at,
              stopped_at, stopped_because, stopped_at_payment)
    ON payout_batch_draft TO money_service;
