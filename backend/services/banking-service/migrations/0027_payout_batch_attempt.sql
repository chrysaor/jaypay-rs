SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_batch_attempt (
    batch_id uuid PRIMARY KEY,
    attempt_key text NOT NULL UNIQUE,
    merchant_id bigint NOT NULL CHECK (merchant_id > 0),
    account_id bigint NOT NULL REFERENCES registered_bank_account,
    amount bigint NOT NULL CHECK (amount > 0),
    currency text NOT NULL CHECK (currency = 'KRW'),
    control_incarnation uuid NOT NULL,
    control_revision bigint NOT NULL CHECK (control_revision > 0),
    recorded_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT payout_batch_attempt_named_by_its_batch CHECK (attempt_key = 'payout-batch-' || batch_id::text)
);

CREATE INDEX payout_batch_attempt_by_account ON payout_batch_attempt (account_id);

CREATE TABLE payout_batch_bank_evidence (
    evidence_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    batch_id uuid NOT NULL REFERENCES payout_batch_attempt,
    answer text NOT NULL CHECK (answer IN (
        'NO_ANSWER', 'NEVER_RECEIVED', 'CANCELLED', 'LANDED', 'STILL_PROCESSING',
        'REFUSED', 'REFUSED_BUT_MOVED'
    )),
    refusal_code text CHECK (refusal_code IN (
        'NO_SUCH_ACCOUNT', 'ACCOUNT_SUSPENDED', 'LIMIT_EXCEEDED',
        'HOLDER_MISMATCH', 'BANK_ERROR', 'OTHER'
    )),
    recorded_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT payout_batch_bank_evidence_refused_with_its_code
        CHECK ((answer IN ('REFUSED', 'REFUSED_BUT_MOVED')) = (refusal_code IS NOT NULL))
);

CREATE INDEX payout_batch_bank_evidence_by_batch ON payout_batch_bank_evidence (batch_id, evidence_id);

CREATE TABLE payout_batch_delivery (
    batch_id uuid NOT NULL REFERENCES payout_batch_attempt,
    kind text NOT NULL CHECK (kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION', 'RETURN', 'HOLD')),
    transaction_number bigint CHECK (transaction_number > 0),
    of_the_account boolean,
    queued_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    generation bigint NOT NULL DEFAULT 0 CHECK (generation >= 0),
    due_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    acknowledged_at timestamptz,
    PRIMARY KEY (batch_id, kind),
    CONSTRAINT payout_batch_delivery_names_what_the_bank_booked
        CHECK ((kind = 'HOLD') = (transaction_number IS NULL)),
    CONSTRAINT payout_batch_delivery_refused_with_its_cause
        CHECK ((kind = 'REFUSAL') = (of_the_account IS NOT NULL))
);

CREATE UNIQUE INDEX payout_batch_delivery_one_outcome ON payout_batch_delivery (batch_id)
    WHERE kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION');

CREATE INDEX payout_batch_delivery_due ON payout_batch_delivery (due_at, batch_id)
    WHERE acknowledged_at IS NULL;

CREATE INDEX payout_batch_delivery_closed ON payout_batch_delivery (due_at, batch_id)
    WHERE acknowledged_at IS NOT NULL AND kind IN ('REFUSAL', 'CANCELLATION');
