SET LOCAL lock_timeout = '5s';

CREATE TABLE old_payout (
    payout_id bigint PRIMARY KEY,
    public_id uuid NOT NULL UNIQUE,
    request_id text NOT NULL UNIQUE,
    payment_id bigint NOT NULL REFERENCES payment (payment_id),
    attempt integer NOT NULL,
    merchant_id bigint NOT NULL,
    amount bigint NOT NULL CHECK (amount >= 0),
    bank_name text NOT NULL,
    bank_account_number text NOT NULL,
    payout_status text NOT NULL CHECK (payout_status IN (
        'PAID', 'NOT_SENT', 'REFUSED', 'PAID_DESPITE_REFUSAL',
        'CLOSED_AS_PAID', 'CLOSED_AS_NOT_PAID', 'CLOSED_BUT_PAID')),
    requested_at timestamptz NOT NULL,
    answered_at timestamptz,
    refusal_code text,
    refusal_message text,
    unanswered_since timestamptz,
    acknowledged_at timestamptz,
    closed_without_the_bank boolean NOT NULL,
    bank_answered_after_close_at timestamptz,
    claim_booked_at timestamptz,
    CONSTRAINT old_payout_one_of_an_attempt UNIQUE (payment_id, attempt),
    CONSTRAINT old_payout_closed_with_the_answer_of_the_bank
        CHECK (payout_status <> 'CLOSED_AS_NOT_PAID' OR NOT closed_without_the_bank
               OR bank_answered_after_close_at IS NOT NULL),
    CONSTRAINT old_payout_seen_by_a_person
        CHECK (payout_status NOT IN ('CLOSED_BUT_PAID', 'PAID_DESPITE_REFUSAL')
               OR acknowledged_at IS NOT NULL)
);

CREATE INDEX old_payout_of_merchant ON old_payout (merchant_id, payout_id);
CREATE INDEX old_payout_status_and_id ON old_payout (payout_status, payout_id);

GRANT SELECT (payout_id, merchant_id, amount, payout_status, requested_at, answered_at)
    ON old_payout TO clickhouse_payment;
