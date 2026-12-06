CREATE TABLE review_action (
    action_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    remittance_id uuid NOT NULL,
    action text NOT NULL,
    status_before text NOT NULL,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    staff text NOT NULL,
    acted_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX review_action_remittance_id ON review_action (remittance_id);

CREATE FUNCTION review_action_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of review_action is neither changed nor deleted';
END;
$$;

CREATE TRIGGER review_action_is_kept BEFORE UPDATE OR DELETE ON review_action
    FOR EACH ROW EXECUTE FUNCTION review_action_is_kept();
