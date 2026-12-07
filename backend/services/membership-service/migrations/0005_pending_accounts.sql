ALTER TABLE membership ADD COLUMN account_state text CHECK (account_state IN ('PENDING', 'CREATED'));
ALTER TABLE membership ADD COLUMN account_pending_since timestamptz;
ALTER TABLE membership ADD COLUMN account_checks integer NOT NULL DEFAULT 0;

CREATE INDEX membership_account_pending ON membership (account_pending_since)
    WHERE account_state = 'PENDING';

CREATE TABLE member_account_action (
    action_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    membership_id bigint NOT NULL,
    action text NOT NULL CHECK (action IN ('CHECK', 'CHECK_AGAIN')),
    outcome text NOT NULL CHECK (outcome IN ('ACCOUNT_CREATED', 'ACCOUNT_MISSING', 'NOT_ANSWERED')),
    acted_by text NOT NULL CHECK (acted_by IN ('STAFF', 'SYSTEM')),
    staff text,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    acted_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT member_account_action_names_who_acted CHECK (
        (acted_by = 'STAFF' AND staff IS NOT NULL) OR (acted_by = 'SYSTEM' AND staff IS NULL)
    )
);

CREATE INDEX member_account_action_of_member ON member_account_action (membership_id, action_id);

CREATE FUNCTION member_account_action_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of member_account_action is neither changed nor deleted';
END;
$$;

CREATE TRIGGER member_account_action_is_kept BEFORE UPDATE OR DELETE ON member_account_action
    FOR EACH ROW EXECUTE FUNCTION member_account_action_is_kept();
