ALTER TABLE ledger_hold
    ADD COLUMN ended_staff_reason_code text,
    ADD COLUMN ended_staff_reason text,
    ADD COLUMN ended_reference text;

CREATE TABLE wallet_reserved_recount (
    recount_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    membership_id bigint NOT NULL,
    reserved_before bigint NOT NULL,
    reserved_after bigint NOT NULL,
    staff text NOT NULL,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    recounted_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX wallet_reserved_recount_member ON wallet_reserved_recount (membership_id);
