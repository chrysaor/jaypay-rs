CREATE TABLE recharge_waiting_for_address (
    message_id uuid PRIMARY KEY,
    recharging_request_id text NOT NULL,
    membership_id text NOT NULL,
    amount bigint NOT NULL,
    recharged_at timestamptz NOT NULL,
    reason text NOT NULL,
    waiting_since timestamptz NOT NULL DEFAULT now(),
    tries integer NOT NULL DEFAULT 0,
    tried_at timestamptz,
    added_at timestamptz,
    added_to text,
    closed_at timestamptz,
    closed_by text,
    closed_code text,
    closed_note text,
    closed_reference text,
    CHECK (added_at IS NULL OR closed_at IS NULL),
    CHECK ((added_at IS NULL) = (added_to IS NULL)),
    CHECK ((closed_at IS NULL) = (closed_by IS NULL) AND (closed_at IS NULL) = (closed_code IS NULL) AND (closed_at IS NULL) = (closed_note IS NULL))
);

CREATE INDEX recharge_waiting_for_address_open ON recharge_waiting_for_address (waiting_since) WHERE added_at IS NULL AND closed_at IS NULL;
