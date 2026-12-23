SET LOCAL lock_timeout = '5s';

CREATE TABLE bank_evidence (
    evidence_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    attempt_key text NOT NULL REFERENCES payout_attempt (attempt_key),
    answer text NOT NULL CHECK (answer IN (
        'NO_ANSWER', 'NEVER_RECEIVED', 'CANCELLED', 'LANDED', 'STILL_PROCESSING',
        'REFUSED', 'REFUSED_BUT_MOVED'
    )),
    refusal_code text CHECK (refusal_code IN (
        'NO_SUCH_ACCOUNT', 'ACCOUNT_SUSPENDED', 'LIMIT_EXCEEDED',
        'HOLDER_MISMATCH', 'BANK_ERROR', 'OTHER'
    )),
    recorded_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((answer IN ('REFUSED', 'REFUSED_BUT_MOVED')) = (refusal_code IS NOT NULL))
);

CREATE INDEX bank_evidence_by_attempt ON bank_evidence (attempt_key, evidence_id);
