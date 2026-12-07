CREATE TABLE durably_outbox (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    message_id uuid NOT NULL UNIQUE,
    key text NOT NULL,
    kind text NOT NULL,
    payload jsonb NOT NULL,
    available_at timestamptz NOT NULL DEFAULT now(),
    attempts integer NOT NULL DEFAULT 0,
    lease_token uuid,
    lease_until timestamptz,
    last_error text,
    published_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX durably_outbox_key_order ON durably_outbox (key, id);

CREATE TABLE webhook_endpoint (
    endpoint_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    merchant_id bigint NOT NULL,
    url text NOT NULL,
    endpoint_status varchar(16) NOT NULL CHECK (endpoint_status IN ('ENABLED', 'DISABLED')),
    sealed_signing_secret text NOT NULL,
    sealed_previous_signing_secret text,
    previous_signing_secret_until timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    disabled_at timestamptz
);

CREATE INDEX webhook_endpoint_of_merchant ON webhook_endpoint (merchant_id, endpoint_id);

CREATE TABLE webhook_endpoint_change (
    change_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    endpoint_id bigint NOT NULL REFERENCES webhook_endpoint,
    merchant_id bigint NOT NULL,
    change varchar(32) NOT NULL CHECK (change IN ('CREATED', 'DISABLED', 'SIGNING_SECRET_ROTATED')),
    url text NOT NULL,
    changed_by text NOT NULL CHECK (changed_by IN ('STAFF', 'MEMBER', 'SYSTEM')),
    staff text,
    member text,
    service text,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    changed_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX webhook_endpoint_change_of_endpoint ON webhook_endpoint_change (endpoint_id, change_id);

CREATE FUNCTION webhook_endpoint_change_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of webhook_endpoint_change is neither changed nor deleted';
END;
$$;

CREATE TRIGGER webhook_endpoint_change_is_kept BEFORE UPDATE OR DELETE ON webhook_endpoint_change
    FOR EACH ROW EXECUTE FUNCTION webhook_endpoint_change_is_kept();

CREATE TABLE webhook_event (
    event_id uuid PRIMARY KEY,
    merchant_id bigint NOT NULL,
    event_type varchar(64) NOT NULL,
    refund_id bigint NOT NULL,
    body text NOT NULL,
    created_at timestamptz NOT NULL
);

CREATE TABLE webhook_delivery (
    delivery_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    event_id uuid NOT NULL REFERENCES webhook_event,
    endpoint_id bigint NOT NULL REFERENCES webhook_endpoint,
    merchant_id bigint NOT NULL,
    delivery_status varchar(16) NOT NULL CHECK (delivery_status IN ('PENDING', 'SUCCEEDED', 'FAILED')),
    attempts integer NOT NULL DEFAULT 0,
    last_status_code integer,
    last_error text,
    last_tried_at timestamptz,
    next_attempt_at timestamptz NOT NULL DEFAULT now(),
    lease_token uuid,
    lease_until timestamptz,
    delivered_at timestamptz,
    failed_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (event_id, endpoint_id)
);

CREATE INDEX webhook_delivery_due ON webhook_delivery (next_attempt_at) WHERE delivery_status = 'PENDING';
CREATE INDEX webhook_delivery_of_merchant ON webhook_delivery (merchant_id, delivery_id);
CREATE INDEX webhook_delivery_by_status ON webhook_delivery (delivery_status, delivery_id);

CREATE TABLE webhook_delivery_action (
    action_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    delivery_id bigint NOT NULL REFERENCES webhook_delivery,
    action varchar(16) NOT NULL CHECK (action IN ('RESENT')),
    attempts_before integer NOT NULL,
    status_before varchar(16) NOT NULL,
    changed_by text NOT NULL CHECK (changed_by IN ('STAFF', 'MEMBER', 'SYSTEM')),
    staff text,
    member text,
    service text,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    acted_at timestamptz NOT NULL DEFAULT now()
);

CREATE FUNCTION webhook_delivery_action_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of webhook_delivery_action is neither changed nor deleted';
END;
$$;

CREATE TRIGGER webhook_delivery_action_is_kept BEFORE UPDATE OR DELETE ON webhook_delivery_action
    FOR EACH ROW EXECUTE FUNCTION webhook_delivery_action_is_kept();

ALTER TABLE merchant_api_key ADD CONSTRAINT merchant_api_key_scopes_known_with_webhooks
    CHECK (scopes <@ ARRAY['CHECKOUT', 'READ', 'REFUND', 'WEBHOOK']);
ALTER TABLE merchant_api_key DROP CONSTRAINT merchant_api_key_scopes_known;
