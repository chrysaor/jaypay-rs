SET LOCAL lock_timeout = '5s';

ALTER TABLE cash_item ADD COLUMN ledger_xid xid8;

UPDATE cash_item item SET ledger_xid = entry.posting_xid
FROM ledger_entry entry
WHERE item.side = 'LEDGER' AND entry.entry_key = item.entry_key;

ALTER TABLE cash_item ADD CONSTRAINT cash_item_of_the_ledger_names_its_transaction
    CHECK ((side = 'LEDGER') = (ledger_xid IS NOT NULL));

CREATE INDEX cash_item_open ON cash_item (account, item_id) WHERE closed_at IS NULL;

ALTER TABLE cash_statement_pin ADD COLUMN kept_revision integer CHECK (kept_revision > 0);

CREATE TABLE cash_bridge_result (
    account text NOT NULL,
    currency text NOT NULL,
    statement_day date NOT NULL,
    number integer NOT NULL CHECK (number >= 1),
    statement_revision integer NOT NULL,
    basis_id bigint NOT NULL REFERENCES bank_balance_accepted_basis,
    ledger_incarnation uuid,
    walked_through xid8 NOT NULL,
    outcome text NOT NULL CHECK (outcome IN ('BALANCED', 'DIFFERENCE')),
    ledger_balance bigint NOT NULL,
    bank_close bigint NOT NULL,
    ledger_at_start bigint NOT NULL,
    bank_at_start bigint NOT NULL,
    ledger_only bigint NOT NULL,
    bank_only bigint NOT NULL,
    gap bigint NOT NULL,
    timing_items integer NOT NULL CHECK (timing_items >= 0),
    exceptions integer NOT NULL CHECK (exceptions >= 0),
    reviews integer NOT NULL CHECK (reviews >= 0),
    payouts integer NOT NULL CHECK (payouts >= 0),
    aggregate_outcome text CHECK (btrim(aggregate_outcome) <> ''),
    aggregate_unexplained bigint,
    aggregate_statement_revision integer,
    agreement text NOT NULL CHECK (agreement IN ('SAME', 'STRICTER', 'MISSED', 'NOT_COMPARABLE')),
    judged_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account, currency, statement_day, number),
    CONSTRAINT cash_bridge_result_is_of_a_pin
        FOREIGN KEY (account, currency, statement_day, statement_revision) REFERENCES cash_statement_pin,
    CONSTRAINT cash_bridge_result_gap_is_what_the_open_items_do_not_explain CHECK (
        gap = (ledger_balance - ledger_at_start) - ledger_only + bank_only - (bank_close - bank_at_start)
    ),
    CONSTRAINT cash_bridge_result_is_balanced_by_no_gap_and_no_exception
        CHECK ((outcome = 'BALANCED') = (gap = 0 AND exceptions = 0)),
    CONSTRAINT cash_bridge_result_counts_reviews_and_payouts_among_the_exceptions
        CHECK (reviews <= exceptions AND payouts <= exceptions),
    CONSTRAINT cash_bridge_result_agrees_with_a_comparison_it_names
        CHECK (agreement = 'NOT_COMPARABLE' OR aggregate_outcome IS NOT NULL)
);

GRANT SELECT, INSERT ON cash_bridge_result TO money_service;
