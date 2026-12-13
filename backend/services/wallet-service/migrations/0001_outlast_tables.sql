CREATE TABLE outlast_outbox (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    message_id uuid NOT NULL UNIQUE,
    key text NOT NULL,
    kind text NOT NULL,
    payload jsonb NOT NULL,
    available_at timestamptz NOT NULL DEFAULT now(),
    attempts integer NOT NULL DEFAULT 0,
    lease_token uuid,
    lease_until timestamptz,
    last_error text
);

CREATE INDEX outlast_outbox_key_order ON outlast_outbox (key, id);

ALTER TABLE outlast_outbox ADD COLUMN published_at timestamptz NOT NULL DEFAULT now();

CREATE TABLE outlast_inbox (
    consumer text NOT NULL,
    message_id uuid NOT NULL,
    received_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (consumer, message_id)
);

CREATE INDEX outlast_inbox_received_at ON outlast_inbox (consumer, received_at);

CREATE TABLE outlast_deadline (
    id uuid PRIMARY KEY,
    kind text NOT NULL,
    payload jsonb NOT NULL,
    due_at timestamptz NOT NULL,
    attempts integer NOT NULL DEFAULT 0,
    lease_token uuid,
    lease_until timestamptz,
    last_error text,
    failed_at timestamptz
);

CREATE INDEX outlast_deadline_due ON outlast_deadline (due_at) WHERE failed_at IS NULL;

ALTER TABLE outlast_deadline ADD COLUMN first_due_at timestamptz;

CREATE TABLE outlast_saga (
    kind text NOT NULL,
    id text NOT NULL,
    state jsonb NOT NULL,
    version bigint NOT NULL,
    deadline_id uuid,
    started_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    PRIMARY KEY (kind, id)
);

CREATE INDEX outlast_saga_ended_at ON outlast_saga (kind, ended_at) WHERE ended_at IS NOT NULL;

