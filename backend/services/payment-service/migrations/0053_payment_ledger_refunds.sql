ALTER TABLE payment_ledger_finding
    ADD COLUMN refund_id bigint,
    DROP CONSTRAINT payment_ledger_finding_kind_check,
    ADD CONSTRAINT payment_ledger_finding_kind_check CHECK (kind IN (
        'PAYMENT_WITHOUT_A_DEBIT', 'DEBIT_OF_A_FAILED_PAYMENT', 'DEBIT_DIFFERS', 'DEBIT_WITHOUT_A_PAYMENT',
        'LEDGER_EVIDENCE_BROKEN', 'STILL_OPEN', 'NOT_COMPARED',
        'REFUND_WITHOUT_AN_ENTRY', 'ENTRY_OF_A_REFUND_NOT_MADE', 'REFUND_DIFFERS',
        'REFUND_ENTRY_WITHOUT_A_REFUND', 'REFUNDS_OVER_THE_PAYMENT', 'REFUND_EVIDENCE_BROKEN',
        'REFUND_STILL_OPEN', 'REFUND_NOT_COMPARED'
    )),
    DROP CONSTRAINT payment_ledger_finding_names_a_payment_or_an_entry,
    ADD CONSTRAINT payment_ledger_finding_names_a_payment_or_an_entry CHECK (
        (payment_id IS NULL) <> (entry_key IS NULL)
        AND (entry_key IS NULL) = (posting_xid IS NULL)
        AND (entry_key IS NULL OR kind IN ('DEBIT_WITHOUT_A_PAYMENT', 'REFUND_ENTRY_WITHOUT_A_REFUND'))
    ),
    ADD CONSTRAINT payment_ledger_finding_names_the_refund_it_is_of CHECK (
        (refund_id IS NOT NULL) = (entry_key IS NULL AND kind IN (
            'REFUND_WITHOUT_AN_ENTRY', 'ENTRY_OF_A_REFUND_NOT_MADE', 'REFUND_DIFFERS',
            'REFUND_ENTRY_WITHOUT_A_REFUND', 'REFUND_EVIDENCE_BROKEN', 'REFUND_STILL_OPEN', 'REFUND_NOT_COMPARED'
        ))
    );

DROP INDEX payment_ledger_finding_open;

CREATE UNIQUE INDEX payment_ledger_finding_open ON payment_ledger_finding (payment_id, refund_id, kind)
    NULLS NOT DISTINCT WHERE cleared_at IS NULL AND payment_id IS NOT NULL;

CREATE INDEX payment_ledger_finding_open_refund ON payment_ledger_finding (refund_id)
    WHERE cleared_at IS NULL AND refund_id IS NOT NULL;

CREATE INDEX payment_ledger_finding_refund_left ON payment_ledger_finding (last_pass_id, refund_id)
    WHERE kind = 'REFUND_NOT_COMPARED' AND cleared_at IS NULL;

DROP INDEX payment_ledger_finding_seen;

CREATE INDEX payment_ledger_finding_seen ON payment_ledger_finding (last_pass_id)
    WHERE kind NOT IN ('STILL_OPEN', 'NOT_COMPARED', 'REFUND_STILL_OPEN', 'REFUND_NOT_COMPARED');

ALTER TABLE payment_ledger_pass
    DROP CONSTRAINT payment_ledger_pass_phase_check,
    ADD CONSTRAINT payment_ledger_pass_phase_check CHECK (phase IN (
        'WALKING', 'LOOKING_AT_ENTRIES', 'LOOKING_BACK', 'COMPARING', 'LOOKING_AGAIN',
        'LOOKING_BACK_AT_REFUNDS', 'COMPARING_REFUNDS', 'LOOKING_AGAIN_AT_REFUNDS', 'ENDED'
    )),
    ADD COLUMN refund_compare_from bigint NOT NULL DEFAULT 0,
    ADD COLUMN refund_compared_to bigint NOT NULL DEFAULT 0,
    ADD COLUMN refund_compare_until bigint NOT NULL DEFAULT 0,
    ADD COLUMN refund_ceiling_id bigint NOT NULL DEFAULT 0,
    ADD COLUMN refunds_read bigint NOT NULL DEFAULT 0 CHECK (refunds_read >= 0),
    ADD COLUMN refunds_matched bigint NOT NULL DEFAULT 0 CHECK (refunds_matched >= 0),
    ADD COLUMN refunds_open bigint NOT NULL DEFAULT 0 CHECK (refunds_open >= 0),
    ADD COLUMN refunds_differing bigint NOT NULL DEFAULT 0 CHECK (refunds_differing >= 0),
    ADD COLUMN refunds_not_compared bigint NOT NULL DEFAULT 0 CHECK (refunds_not_compared >= 0),
    ADD CONSTRAINT payment_ledger_pass_stays_in_its_range_of_refunds CHECK (
        0 <= refund_compare_from AND refund_compare_from <= refund_compared_to
        AND refund_compared_to <= refund_compare_until AND refund_compare_until <= refund_ceiling_id
    ),
    ADD CONSTRAINT payment_ledger_pass_counts_each_refund_once CHECK (
        refunds_read = refunds_matched + refunds_open + refunds_differing + refunds_not_compared
    ),
    ADD CONSTRAINT payment_ledger_pass_reaches_its_last_refund_or_gave_up CHECK (
        ended_at IS NULL OR gave_up OR refund_compared_to = refund_compare_until
    ),
    DROP CONSTRAINT payment_ledger_pass_result_says_what_was_shown,
    ADD CONSTRAINT payment_ledger_pass_result_says_what_was_shown CHECK (
        result IS NULL OR result = CASE
            WHEN gave_up OR not_compared > 0 OR refunds_not_compared > 0 OR entries_not_asked > 0 OR NOT walked
                    OR ledger_went_back OR walk_until = walk_from
                THEN 'INCOMPLETE'
            WHEN findings > 0 THEN 'MISMATCH'
            ELSE 'PASS'
        END
    );
