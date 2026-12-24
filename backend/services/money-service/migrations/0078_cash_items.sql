SET LOCAL lock_timeout = '5s';

CREATE TABLE cash_statement_taken (
    account text NOT NULL,
    currency text NOT NULL,
    statement_day date NOT NULL,
    revision integer NOT NULL,
    taken_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account, currency, statement_day, revision),
    FOREIGN KEY (account, currency, statement_day, revision) REFERENCES cash_statement_pin
);

CREATE TABLE cash_item (
    item_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account text NOT NULL CHECK (btrim(account) <> ''),
    currency text NOT NULL CHECK (btrim(currency) <> ''),
    side text NOT NULL CHECK (side IN ('LEDGER', 'BANK')),
    line_id bigint UNIQUE REFERENCES ledger_line (line_id),
    entry_key text CHECK (btrim(entry_key) <> ''),
    transaction_number bigint CHECK (transaction_number > 0),
    statement_day date,
    statement_revision integer CHECK (statement_revision > 0),
    request_id text CHECK (btrim(request_id) <> ''),
    amount bigint NOT NULL CHECK (amount <> 0),
    occurred_at timestamptz NOT NULL,
    first_day date NOT NULL,
    state text NOT NULL CHECK (state IN (
        'UNMATCHED', 'AMBIGUOUS', 'AMOUNT_MISMATCH', 'SOURCE_INCOMPLETE', 'IDENTIFIED_TIMING_DIFFERENCE'
    )),
    detail text CHECK (detail IN (
        'FAMILY_NAMES_NO_REQUEST', 'PAYOUT_WITHOUT_RESERVATION', 'SEVERAL_CANDIDATES', 'ALLOCATION_CONFLICT',
        'ALLOCATED_LINE_CHANGED', 'ALLOCATED_LINE_WITHDRAWN', 'LINE_WITHDRAWN'
    )),
    evidence text CHECK (btrim(evidence) <> ''),
    seen_at timestamptz NOT NULL DEFAULT now(),
    judged_at timestamptz,
    closed_at timestamptz,
    CONSTRAINT cash_item_names_a_transaction_once UNIQUE (account, currency, transaction_number),
    CONSTRAINT cash_item_names_its_side CHECK (
        (side = 'LEDGER' AND num_nulls(line_id, entry_key) = 0
            AND num_nonnulls(transaction_number, statement_day, statement_revision) = 0)
        OR (side = 'BANK' AND num_nonnulls(line_id, entry_key) = 0
            AND num_nulls(transaction_number, statement_day, statement_revision, request_id) = 0)
    ),
    CONSTRAINT cash_item_timing_has_evidence CHECK (
        (state = 'IDENTIFIED_TIMING_DIFFERENCE') = (evidence IS NOT NULL)
    )
);

CREATE INDEX cash_item_open_of_request ON cash_item (account, currency, side, request_id)
    WHERE closed_at IS NULL AND request_id IS NOT NULL;
CREATE INDEX cash_item_of_statement_day ON cash_item (account, currency, statement_day) WHERE side = 'BANK';

ALTER TABLE cash_allocation ADD COLUMN ledger_day date NOT NULL;
CREATE INDEX cash_allocation_of_bank_day ON cash_allocation (account, currency, statement_day);
CREATE INDEX cash_allocation_of_ledger_day ON cash_allocation (account, currency, ledger_day);

ALTER TABLE cash_pass
    ADD COLUMN walked_to text CHECK (btrim(walked_to) <> ''),
    ADD COLUMN walked_incarnation uuid,
    DROP CONSTRAINT cash_pass_incomplete_reason_check,
    ADD CONSTRAINT cash_pass_incomplete_reason_check CHECK (incomplete_reason IN (
        'BANKING_DID_NOT_ANSWER', 'LIST_IS_STALE', 'STATEMENT_NOT_KEPT', 'CHAIN_NOT_VERIFIED',
        'FINAL_DAY_CORRECTED', 'NO_ANCHOR', 'STORE_FAILED', 'BANK_DISAGREES', 'DAY_NOT_LISTED',
        'STATEMENT_TOO_LARGE', 'START_NOT_THE_LEDGER', 'LEDGER_WENT_BACK'
    ));

GRANT SELECT, INSERT ON cash_statement_taken, cash_item TO money_service;
GRANT UPDATE (statement_day, statement_revision, request_id, amount, occurred_at, first_day, state, detail,
    judged_at, closed_at) ON cash_item TO money_service;
GRANT UPDATE (walked_to, walked_incarnation) ON cash_pass TO money_service;
