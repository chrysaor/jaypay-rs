CREATE TABLE merchant_refund_control (
    merchant_id bigint PRIMARY KEY,
    refunds_enabled boolean NOT NULL,
    daily_amount_limit bigint CHECK (daily_amount_limit IS NULL OR daily_amount_limit >= 0),
    daily_count_limit integer CHECK (daily_count_limit IS NULL OR daily_count_limit >= 0),
    changed_at timestamptz NOT NULL
);

CREATE TABLE merchant_refund_control_change (
    change_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    merchant_id bigint NOT NULL,
    refunds_enabled_before boolean NOT NULL,
    refunds_enabled boolean NOT NULL,
    daily_amount_limit_before bigint,
    daily_amount_limit bigint,
    daily_count_limit_before integer,
    daily_count_limit integer,
    changed_by text NOT NULL CHECK (changed_by IN ('STAFF', 'MEMBER', 'SYSTEM')),
    staff text,
    service text,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    changed_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX merchant_refund_control_change_of_merchant
    ON merchant_refund_control_change (merchant_id, change_id);

CREATE FUNCTION merchant_refund_control_change_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of merchant_refund_control_change is neither changed nor deleted';
END;
$$;

CREATE TRIGGER merchant_refund_control_change_is_kept BEFORE UPDATE OR DELETE ON merchant_refund_control_change
    FOR EACH ROW EXECUTE FUNCTION merchant_refund_control_change_is_kept();

CREATE TABLE refund_approval (
    approval_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    refund_id bigint NOT NULL UNIQUE REFERENCES refund,
    payment_id bigint NOT NULL,
    merchant_id bigint NOT NULL,
    amount bigint NOT NULL,
    requester_kind varchar(16) NOT NULL,
    requester varchar(255) NOT NULL,
    decision text NOT NULL CHECK (decision IN ('APPROVED', 'REFUSED')),
    changed_by text NOT NULL CHECK (changed_by IN ('STAFF', 'MEMBER', 'SYSTEM')),
    staff text,
    service text,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    decided_at timestamptz NOT NULL DEFAULT now()
);

CREATE FUNCTION refund_approval_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of refund_approval is neither changed nor deleted';
END;
$$;

CREATE TRIGGER refund_approval_is_kept BEFORE UPDATE OR DELETE ON refund_approval
    FOR EACH ROW EXECUTE FUNCTION refund_approval_is_kept();

ALTER TABLE refund ADD COLUMN reference text;
ALTER TABLE refund ADD COLUMN approval_reason varchar(32);

CREATE INDEX refund_of_merchant_by_time ON refund (merchant_id, requested_at);

ALTER TABLE merchant_api_key ADD COLUMN scopes text[] NOT NULL DEFAULT ARRAY['CHECKOUT', 'READ', 'REFUND'];
ALTER TABLE merchant_api_key ADD CONSTRAINT merchant_api_key_scopes_known
    CHECK (scopes <@ ARRAY['CHECKOUT', 'READ', 'REFUND']);
