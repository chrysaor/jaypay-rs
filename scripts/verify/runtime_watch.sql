CREATE TABLE watches (
    batch text PRIMARY KEY REFERENCES intakes,
    generation uuid,
    checkpoint text NOT NULL
);

CREATE TABLE observations (
    batch text REFERENCES watches,
    version text,
    uid text,
    kind text NOT NULL CHECK (kind IN ('ADDED', 'MODIFIED', 'DELETED')),
    PRIMARY KEY (batch, version, uid)
);

CREATE FUNCTION watch_open(p_batch text, initial text) RETURNS jsonb LANGUAGE plpgsql AS $$
DECLARE
    current_watch watches;
BEGIN
    IF NOT lock_authority(1) OR NOT EXISTS (
        SELECT FROM intakes WHERE batch = p_batch AND state = 'collecting' AND starts IS NOT NULL
    ) THEN
        RETURN NULL;
    END IF;
    INSERT INTO watches VALUES (p_batch, gen_random_uuid(), initial)
    ON CONFLICT (batch) DO UPDATE SET generation = gen_random_uuid()
    RETURNING * INTO current_watch;
    RETURN jsonb_build_array(current_watch.generation, current_watch.checkpoint);
END;
$$;

CREATE FUNCTION watch_step(p_batch text, reader uuid, previous text, next_version text,
                           observation jsonb, reason text) RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
    IF reader IS NULL OR NOT lock_authority(1) OR NOT EXISTS (
        SELECT FROM watches JOIN intakes USING (batch)
        WHERE batch = p_batch AND generation = reader AND state = 'collecting'
    ) THEN
        RETURN false;
    END IF;
    IF reason IS NOT NULL THEN
        UPDATE watches SET generation = NULL WHERE batch = p_batch;
        IF reason <> 'disconnect' THEN
            PERFORM health_hold(p_batch, ARRAY[reason]);
        END IF;
        RETURN true;
    END IF;
    IF NOT EXISTS (SELECT FROM watches WHERE batch = p_batch AND checkpoint = previous) THEN
        RETURN false;
    END IF;
    IF EXISTS (SELECT FROM observations WHERE batch = p_batch AND version = next_version
               AND (previous <> next_version OR (uid = observation->>1 AND kind <> observation->>0))) THEN
        PERFORM health_hold(p_batch, ARRAY['conflict']);
        RETURN false;
    END IF;
    UPDATE watches SET checkpoint = next_version WHERE batch = p_batch;
    IF observation IS NOT NULL THEN
        INSERT INTO observations VALUES (p_batch, next_version, observation->>1, observation->>0)
        ON CONFLICT DO NOTHING;
    END IF;
    RETURN true;
END;
$$;

CREATE FUNCTION guard_watch() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.state = 'sealed' THEN
        NEW.state := 'held';
        NEW.causes := array_append(NEW.causes, 'incomplete');
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER guard_watch BEFORE UPDATE ON intakes
FOR EACH ROW EXECUTE FUNCTION guard_watch();
