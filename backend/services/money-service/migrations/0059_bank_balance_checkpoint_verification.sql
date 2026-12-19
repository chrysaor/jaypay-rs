CREATE TABLE bank_balance_checkpoint_verification (
    verification_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    checkpoint_id bigint NOT NULL REFERENCES bank_balance_checkpoint,
    watermark xid8 NOT NULL,
    cut_off timestamptz NOT NULL,
    state text NOT NULL,
    eligibility_before text,
    eligibility_after text,
    kept bigint[] NOT NULL CHECK (cardinality(kept) = 7),
    counted bigint[] CHECK (cardinality(counted) = 7),
    lines_not_of_their_entry bigint CHECK (lines_not_of_their_entry >= 0),
    scan_failure text,
    snapshot_xmin xid8,
    failure text,
    started_at timestamptz NOT NULL,
    ended_at timestamptz NOT NULL,
    CHECK ((failure IS NULL) = (counted IS NOT NULL AND snapshot_xmin IS NOT NULL)),
    CHECK ((failure IS NOT NULL AND lines_not_of_their_entry IS NULL AND scan_failure IS NULL)
        OR (failure IS NULL AND (lines_not_of_their_entry IS NULL) <> (scan_failure IS NULL))),
    CHECK ((eligibility_before IS NULL) = (eligibility_after IS NULL))
);

CREATE INDEX bank_balance_checkpoint_verification_checkpoint
    ON bank_balance_checkpoint_verification (checkpoint_id, verification_id);

CREATE TABLE bank_balance_integrity_finding (
    finding_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    line_id bigint NOT NULL UNIQUE,
    entry_key text NOT NULL,
    line_posting_xid xid8,
    entry_posting_xid xid8,
    account_type text NOT NULL,
    amount bigint NOT NULL,
    found_by text NOT NULL,
    found_in_checkpoint_id bigint REFERENCES bank_balance_checkpoint,
    found_by_verification_id bigint REFERENCES bank_balance_checkpoint_verification,
    found_at timestamptz NOT NULL DEFAULT now(),
    CHECK (line_posting_xid IS DISTINCT FROM entry_posting_xid),
    CHECK (num_nonnulls(found_in_checkpoint_id, found_by_verification_id) <= 1)
);
