-- Only the disposable health rehearsal has a public payload.
ALTER TABLE attempts ADD COLUMN message jsonb;

CREATE FUNCTION reserve_health(p_batch text, p_message jsonb) RETURNS jsonb LANGUAGE plpgsql AS $$
DECLARE
    attempt uuid;
    result jsonb;
BEGIN
    IF NOT lock_authority(1) OR NOT eligible(p_batch, 'health') THEN
        RETURN NULL;
    END IF;
    SELECT id INTO attempt FROM attempts
    WHERE epoch = 1 AND batch = p_batch AND category = 'health' AND state = 'reserved';
    IF NOT FOUND THEN
        attempt := claim(1, p_batch, 'health');
        UPDATE attempts SET message = p_message WHERE id = attempt;
    END IF;
    SELECT jsonb_build_object('id', id, 'destination', destination, 'message', message)
    INTO result FROM attempts WHERE id = attempt;
    RETURN result;
END;
$$;
