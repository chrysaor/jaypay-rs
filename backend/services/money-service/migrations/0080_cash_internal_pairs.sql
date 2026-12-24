SET LOCAL lock_timeout = '5s';

ALTER TABLE cash_item ADD COLUMN pair_key text CHECK (btrim(pair_key) <> '');

UPDATE cash_item SET pair_key = CASE
        WHEN right(request_id, 7) = '-refund' AND length(request_id) > 16 THEN left(request_id, -7)
        ELSE request_id
    END
WHERE side = 'BANK' AND left(request_id, 9) = 'recharge-' AND length(request_id) > 9;

UPDATE cash_item SET pair_key = CASE
        WHEN held.top_up IS NOT NULL THEN held.top_up
        WHEN change.refunded_request_id IS NOT NULL THEN
            CASE WHEN change.refunded_request_id ~ '^remittance-.+-decrease$'
                THEN change.refunded_request_id END
        WHEN item.entry_key ~ '^remittance-.+-increase$'
            THEN left(item.entry_key, -9) || '-decrease'
        WHEN item.entry_key ~ '^[A-Za-z0-9_-]{1,64}$' THEN item.entry_key
    END
FROM cash_item item
LEFT JOIN LATERAL (SELECT min(line.account_owner) AS top_up FROM ledger_line line
    WHERE line.entry_key = item.entry_key AND line.account_type = 'RECHARGE_SUSPENSE') held ON true
LEFT JOIN wallet_change change ON change.request_id = item.entry_key
WHERE item.item_id = cash_item.item_id AND cash_item.side = 'LEDGER';

CREATE INDEX cash_item_open_of_pair_key ON cash_item (account, side, pair_key)
    WHERE closed_at IS NULL AND pair_key IS NOT NULL;

GRANT UPDATE (pair_key) ON cash_item TO money_service;

CREATE TABLE cash_internal_pair (
    pair_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account text NOT NULL CHECK (btrim(account) <> ''),
    currency text NOT NULL CHECK (currency = 'KRW'),
    kind text NOT NULL CHECK (kind IN (
        'MEMBER_REMITTANCE_RECEIVED', 'MEMBER_REMITTANCE_REFUNDED', 'HELD_TOP_UP_CREDITED',
        'TOP_UP_REFUNDED_BEFORE_ANY_ENTRY', 'HOLD_RELEASED_AFTER_ITS_REFUND'
    )),
    business_id text NOT NULL CHECK (btrim(business_id) <> ''),
    confirmed_status text NOT NULL CHECK (confirmed_status IN ('SUCCEEDED', 'FAILED')),
    side text NOT NULL CHECK (side IN ('LEDGER', 'BANK')),
    first_item bigint NOT NULL UNIQUE REFERENCES cash_item,
    second_item bigint NOT NULL UNIQUE REFERENCES cash_item,
    first_amount bigint NOT NULL CHECK (first_amount <> 0),
    second_amount bigint NOT NULL,
    first_day date NOT NULL,
    second_day date NOT NULL,
    first_entry_key text CHECK (btrim(first_entry_key) <> ''),
    second_entry_key text CHECK (btrim(second_entry_key) <> ''),
    first_line_id bigint UNIQUE REFERENCES ledger_line (line_id),
    second_line_id bigint UNIQUE REFERENCES ledger_line (line_id),
    first_xid xid8,
    second_xid xid8,
    first_transaction_number bigint CHECK (first_transaction_number > 0),
    second_transaction_number bigint CHECK (second_transaction_number > 0),
    first_request_id text CHECK (btrim(first_request_id) <> ''),
    second_request_id text CHECK (btrim(second_request_id) <> ''),
    first_revision integer,
    second_revision integer,
    first_booked_second bigint,
    first_booked_nanosecond integer CHECK (first_booked_nanosecond BETWEEN 0 AND 999999999),
    second_booked_second bigint,
    second_booked_nanosecond integer CHECK (second_booked_nanosecond BETWEEN 0 AND 999999999),
    proven_by_pair bigint REFERENCES cash_internal_pair,
    recorded_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT cash_internal_pair_is_of_two_items CHECK (first_item <> second_item),
    CONSTRAINT cash_internal_pair_moves_nothing CHECK (first_amount + second_amount = 0),
    CONSTRAINT cash_internal_pair_side_is_of_its_kind
        CHECK ((side = 'BANK') = (kind = 'TOP_UP_REFUNDED_BEFORE_ANY_ENTRY')),
    CONSTRAINT cash_internal_pair_status_is_of_its_kind CHECK ((confirmed_status = 'FAILED')
        = (kind IN ('TOP_UP_REFUNDED_BEFORE_ANY_ENTRY', 'HOLD_RELEASED_AFTER_ITS_REFUND'))),
    CONSTRAINT cash_internal_pair_names_the_legs_of_its_side CHECK (
        (side = 'LEDGER'
            AND num_nulls(first_entry_key, second_entry_key, first_line_id, second_line_id,
                first_xid, second_xid) = 0
            AND num_nonnulls(first_transaction_number, second_transaction_number, first_request_id,
                second_request_id, first_revision, second_revision, first_booked_second,
                first_booked_nanosecond, second_booked_second, second_booked_nanosecond) = 0)
        OR (side = 'BANK'
            AND num_nonnulls(first_entry_key, second_entry_key, first_line_id, second_line_id,
                first_xid, second_xid) = 0
            AND num_nulls(first_transaction_number, second_transaction_number, first_request_id,
                second_request_id, first_revision, second_revision, first_booked_second,
                first_booked_nanosecond, second_booked_second, second_booked_nanosecond) = 0)
    ),
    CONSTRAINT cash_internal_pair_of_a_statement_names_its_pins
        FOREIGN KEY (account, currency, first_day, first_revision) REFERENCES cash_statement_pin,
    CONSTRAINT cash_internal_pair_of_a_statement_names_both_pins
        FOREIGN KEY (account, currency, second_day, second_revision) REFERENCES cash_statement_pin,
    CONSTRAINT cash_internal_pair_late_hold_names_the_refund
        CHECK ((kind = 'HOLD_RELEASED_AFTER_ITS_REFUND') = (proven_by_pair IS NOT NULL)),
    CONSTRAINT cash_internal_pair_is_one_of_its_business UNIQUE (account, currency, kind, business_id),
    CONSTRAINT cash_internal_pair_names_a_transaction_once
        UNIQUE (account, currency, first_transaction_number),
    CONSTRAINT cash_internal_pair_names_a_second_transaction_once
        UNIQUE (account, currency, second_transaction_number)
);

CREATE UNIQUE INDEX cash_internal_pair_one_of_a_remittance
    ON cash_internal_pair (account, currency, business_id)
    WHERE kind IN ('MEMBER_REMITTANCE_RECEIVED', 'MEMBER_REMITTANCE_REFUNDED');
CREATE INDEX cash_internal_pair_first_day ON cash_internal_pair (account, currency, first_day);
CREATE INDEX cash_internal_pair_second_day ON cash_internal_pair (account, currency, second_day);

GRANT SELECT, INSERT ON cash_internal_pair TO money_service;
