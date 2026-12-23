CREATE TABLE payment_ledger_late_refund (
    refund_id bigint NOT NULL CHECK (refund_id > 0),
    payment_id bigint NOT NULL CHECK (payment_id > 0),
    walked_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (refund_id, payment_id)
);

ALTER TABLE payment_ledger_finding
    DROP CONSTRAINT payment_ledger_finding_names_a_payment_or_an_entry,
    DROP CONSTRAINT payment_ledger_finding_names_the_refund_it_is_of;

UPDATE payment_ledger_finding SET entry_key = 'refund:' || payment_id || ':' || refund_id
WHERE kind = 'REFUND_ENTRY_WITHOUT_A_REFUND' AND entry_key IS NULL;

ALTER TABLE payment_ledger_finding
    ADD CONSTRAINT payment_ledger_finding_names_a_payment_or_an_entry CHECK (
        (payment_id IS NULL) = (posting_xid IS NOT NULL)
        AND (entry_key IS NOT NULL) = (payment_id IS NULL OR kind = 'REFUND_ENTRY_WITHOUT_A_REFUND')
        AND (payment_id IS NOT NULL OR kind IN ('DEBIT_WITHOUT_A_PAYMENT', 'REFUND_ENTRY_WITHOUT_A_REFUND'))
    ),
    ADD CONSTRAINT payment_ledger_finding_names_the_refund_it_is_of CHECK (
        (refund_id IS NOT NULL) = (payment_id IS NOT NULL AND kind IN (
            'REFUND_WITHOUT_AN_ENTRY', 'ENTRY_OF_A_REFUND_NOT_MADE', 'REFUND_DIFFERS',
            'REFUND_ENTRY_WITHOUT_A_REFUND', 'REFUND_EVIDENCE_BROKEN', 'REFUND_STILL_OPEN', 'REFUND_NOT_COMPARED'
        ))
        AND (refund_id IS NULL OR entry_key IS NULL OR entry_key = 'refund:' || payment_id || ':' || refund_id)
    );

ALTER TABLE payment_ledger_pass
    ADD COLUMN refund_entries bigint NOT NULL DEFAULT 0 CHECK (refund_entries >= 0),
    ADD COLUMN looked_after_payment bigint NOT NULL DEFAULT 0 CHECK (looked_after_payment >= 0);

UPDATE payment_ledger_pass SET walked = false, result = 'INCOMPLETE',
    walk_stopped_by = 'this pass did not look at the entries of refunds'
WHERE result IN ('PASS', 'MISMATCH');

UPDATE payment_ledger_pass SET walked = false, walk_from = NULL, walk_until = NULL, walk_after = NULL,
    walk_bound_since = NULL, entry_asked_after = NULL, ledger_incarnation = NULL,
    walk_stopped_by = CASE WHEN phase <> 'WALKING'
        THEN coalesce(walk_stopped_by, 'this pass did not look at the entries of refunds') END,
    steps = steps + 1
WHERE pass_id = (SELECT max(pass_id) FROM payment_ledger_pass);
