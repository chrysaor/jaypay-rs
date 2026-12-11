CREATE TABLE account_balance_recount (
    recount_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account_type text NOT NULL,
    account_owner text NOT NULL,
    currency text NOT NULL,
    booked_before bigint,
    booked_after bigint NOT NULL,
    staff text NOT NULL,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    recounted_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX account_balance_recount_account
    ON account_balance_recount (account_type, account_owner, currency);
