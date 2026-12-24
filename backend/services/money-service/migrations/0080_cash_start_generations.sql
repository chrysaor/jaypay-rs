SET LOCAL lock_timeout = '5s';

ALTER TABLE cash_genesis
    DROP COLUMN the_only_row,
    ADD COLUMN generation integer NOT NULL DEFAULT 1,
    ADD COLUMN request_id uuid,
    ADD COLUMN staff text CHECK (length(staff) BETWEEN 1 AND 200),
    ADD COLUMN reason_code text CHECK (length(reason_code) BETWEEN 1 AND 64),
    ADD COLUMN reason text CHECK (length(reason) BETWEEN 1 AND 1000),
    ADD COLUMN reference text CHECK (length(reference) BETWEEN 1 AND 200),
    ADD COLUMN stopped_for text CHECK (stopped_for IN ('FINAL_DAY_CORRECTED', 'START_NOT_THE_LEDGER')),
    ADD COLUMN stopped_day date,
    ADD COLUMN stopped_document text CHECK (btrim(stopped_document) <> ''),
    ADD PRIMARY KEY (generation),
    ADD CONSTRAINT cash_genesis_counts_from_one CHECK (generation >= 1),
    ADD CONSTRAINT cash_genesis_answers_a_request_once UNIQUE (request_id),
    ADD CONSTRAINT cash_genesis_after_the_first_is_set_by_a_person CHECK (
        num_nonnulls(request_id, staff, reason_code, reason, reference, stopped_for, stopped_day) IN (0, 7)
        AND (generation = 1) = (staff IS NULL)
    ),
    ADD CONSTRAINT cash_genesis_names_the_document_it_was_stopped_by CHECK (
        (stopped_document IS NOT NULL) = (stopped_for IS NOT DISTINCT FROM 'FINAL_DAY_CORRECTED')
        AND (stopped_for IS DISTINCT FROM 'FINAL_DAY_CORRECTED' OR stopped_day - statement_day IN (0, 1))
    );
ALTER TABLE cash_genesis ALTER COLUMN generation DROP DEFAULT;

ALTER TABLE cash_statement_pin
    ADD COLUMN generation integer NOT NULL DEFAULT 1 REFERENCES cash_genesis;
ALTER TABLE cash_statement_pin ALTER COLUMN generation DROP DEFAULT;

ALTER TABLE cash_pass
    DROP CONSTRAINT cash_pass_incomplete_reason_check,
    ADD CONSTRAINT cash_pass_incomplete_reason_check CHECK (incomplete_reason IN (
        'BANKING_DID_NOT_ANSWER', 'LIST_IS_STALE', 'STATEMENT_NOT_KEPT', 'CHAIN_NOT_VERIFIED',
        'FINAL_DAY_CORRECTED', 'NO_ANCHOR', 'STORE_FAILED', 'BANK_DISAGREES', 'DAY_NOT_LISTED',
        'STATEMENT_TOO_LARGE', 'START_NOT_THE_LEDGER', 'LEDGER_WENT_BACK', 'START_STILL_WATCHED'
    ));
