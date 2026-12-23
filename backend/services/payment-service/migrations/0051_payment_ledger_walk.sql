ALTER TABLE payment_ledger_pass
    ALTER COLUMN phase SET DEFAULT 'WALKING',
    DROP CONSTRAINT payment_ledger_pass_phase_check,
    ADD CONSTRAINT payment_ledger_pass_phase_check CHECK (phase IN (
        'WALKING', 'LOOKING_AT_ENTRIES', 'LOOKING_BACK', 'COMPARING', 'LOOKING_AGAIN', 'ENDED'
    )),
    ADD COLUMN walk_from text CHECK (walk_from ~ '^[0-9]{1,20}$'),
    ADD COLUMN walk_until text CHECK (walk_until ~ '^[0-9]{1,20}$'),
    ADD COLUMN walk_after text CHECK (length(walk_after) BETWEEN 1 AND 2100),
    ADD COLUMN entry_asked_after text CHECK (length(entry_asked_after) BETWEEN 1 AND 2100),
    ADD COLUMN walk_bound_since timestamptz,
    ADD COLUMN ledger_incarnation text CHECK (length(ledger_incarnation) BETWEEN 1 AND 200),
    ADD COLUMN walked boolean NOT NULL DEFAULT false,
    ADD COLUMN walk_stopped_by text CHECK (length(walk_stopped_by) BETWEEN 1 AND 4000),
    ADD COLUMN ledger_went_back boolean NOT NULL DEFAULT false,
    ADD COLUMN entries_read bigint NOT NULL DEFAULT 0 CHECK (entries_read >= 0),
    ADD COLUMN payment_entries bigint NOT NULL DEFAULT 0 CHECK (payment_entries >= 0),
    ADD COLUMN entries_not_asked bigint NOT NULL DEFAULT 0 CHECK (entries_not_asked >= 0),
    ADD COLUMN entries_without_a_transaction_id boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT payment_ledger_pass_walks_up_to_a_bound CHECK (
        (walk_after IS NULL OR walk_until IS NOT NULL)
        AND (walk_until IS NULL OR walk_bound_since IS NOT NULL)
    ),
    ADD CONSTRAINT payment_ledger_pass_walked_to_its_bound CHECK (
        NOT walked OR (walk_until IS NOT NULL AND walk_after IS NULL AND walk_stopped_by IS NULL)
    ),
    DROP CONSTRAINT payment_ledger_pass_result_says_what_was_shown;

UPDATE payment_ledger_pass SET result = 'INCOMPLETE' WHERE result IN ('PASS', 'MISMATCH');

ALTER TABLE payment_ledger_pass
    ADD CONSTRAINT payment_ledger_pass_result_says_what_was_shown CHECK (
        result IS NULL OR result = CASE
            WHEN gave_up OR not_compared > 0 OR entries_not_asked > 0 OR NOT walked OR ledger_went_back
                    OR walk_until = walk_from
                THEN 'INCOMPLETE'
            WHEN findings > 0 THEN 'MISMATCH'
            ELSE 'PASS'
        END
    );

ALTER TABLE payment_ledger_finding
    ALTER COLUMN payment_id DROP NOT NULL,
    ADD COLUMN entry_key text CHECK (length(entry_key) BETWEEN 1 AND 255),
    ADD COLUMN posting_xid text CHECK (posting_xid ~ '^[0-9]{1,20}$'),
    ADD CONSTRAINT payment_ledger_finding_names_a_payment_or_an_entry CHECK (
        (payment_id IS NULL) <> (entry_key IS NULL)
        AND (entry_key IS NULL) = (posting_xid IS NULL)
        AND (entry_key IS NULL OR kind = 'DEBIT_WITHOUT_A_PAYMENT')
    );

CREATE UNIQUE INDEX payment_ledger_finding_open_entry ON payment_ledger_finding (entry_key)
    WHERE cleared_at IS NULL AND entry_key IS NOT NULL;

CREATE INDEX payment_ledger_finding_entry_to_ask_for ON payment_ledger_finding (finding_id)
    WHERE cleared_at IS NULL AND entry_key IS NOT NULL;

CREATE TABLE payment_ledger_late_debit (
    payment_id bigint PRIMARY KEY CHECK (payment_id > 0),
    walked_at timestamptz NOT NULL DEFAULT now()
);
