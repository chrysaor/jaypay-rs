ALTER TABLE review_action ADD COLUMN reason_code text;

ALTER TABLE review_action ADD COLUMN reference text;

CREATE FUNCTION review_action_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of review_action is neither changed nor deleted';
END;
$$;

CREATE TRIGGER review_action_is_kept BEFORE UPDATE OR DELETE ON review_action
    FOR EACH ROW EXECUTE FUNCTION review_action_is_kept();
