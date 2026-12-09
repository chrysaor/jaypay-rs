CREATE TABLE wallet_recharged_set_aside (
    message_id uuid PRIMARY KEY,
    request_id text NOT NULL,
    membership_id text NOT NULL,
    payload jsonb NOT NULL,
    attempts integer NOT NULL,
    last_error text,
    set_aside_at timestamptz NOT NULL DEFAULT now(),
    sent_again_at timestamptz
);
