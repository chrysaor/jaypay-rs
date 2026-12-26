SET LOCAL lock_timeout = '5s';

ALTER TABLE payment_ledger_finding
    DROP CONSTRAINT payment_ledger_finding_kind_check,
    ADD CONSTRAINT payment_ledger_finding_kind_check CHECK (kind IN (
        'PAYMENT_WITHOUT_A_DEBIT', 'DEBIT_OF_A_FAILED_PAYMENT', 'DEBIT_DIFFERS', 'DEBIT_WITHOUT_A_PAYMENT',
        'LEDGER_EVIDENCE_BROKEN', 'STILL_OPEN', 'NOT_COMPARED',
        'REFUND_WITHOUT_AN_ENTRY', 'ENTRY_OF_A_REFUND_NOT_MADE', 'REFUND_DIFFERS',
        'REFUND_ENTRY_WITHOUT_A_REFUND', 'REFUNDS_OVER_THE_PAYMENT', 'REFUND_EVIDENCE_BROKEN',
        'REFUND_STILL_OPEN', 'REFUND_NOT_COMPARED',
        'PAYOUT_WITHOUT_AN_ENTRY', 'ENTRY_OF_A_PAYOUT_NOT_MADE', 'PAYOUT_DIFFERS'
    )) NOT VALID;

CREATE TABLE payment_ledger_late_payout (
    payment_id bigint PRIMARY KEY CHECK (payment_id > 0),
    started_at timestamptz NOT NULL DEFAULT now()
);
