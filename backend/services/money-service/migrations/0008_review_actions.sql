ALTER TABLE wallet_change ADD COLUMN review_attempts integer, ADD COLUMN review_error text;

CREATE TABLE review_action (
    action_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    request_id varchar(255) NOT NULL,
    action text NOT NULL,
    outcome text NOT NULL,
    reason text NOT NULL,
    staff text NOT NULL,
    acted_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX review_action_request_id ON review_action (request_id);
