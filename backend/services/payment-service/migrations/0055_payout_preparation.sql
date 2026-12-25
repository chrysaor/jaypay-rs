CREATE TABLE payout_preparation (
    payment_id bigint PRIMARY KEY REFERENCES payment (payment_id),
    started_at timestamptz NOT NULL DEFAULT now(),
    claimed_at timestamptz,
    account_id bigint CHECK (account_id > 0),
    control_incarnation uuid,
    obligation_revision bigint CHECK (obligation_revision > 0),
    CHECK ((claimed_at IS NULL) = (account_id IS NULL)
       AND (claimed_at IS NULL) = (control_incarnation IS NULL)
       AND (claimed_at IS NULL) = (obligation_revision IS NULL))
);
