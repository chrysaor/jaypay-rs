CREATE TABLE coverage (
    batch text PRIMARY KEY REFERENCES intakes,
    reference jsonb NOT NULL,
    reports jsonb NOT NULL,
    checkpoint text NOT NULL,
    reader uuid NOT NULL DEFAULT gen_random_uuid(),
    trace jsonb NOT NULL DEFAULT '[]',
    frozen boolean NOT NULL DEFAULT false,
    accepted boolean NOT NULL DEFAULT false
);

CREATE OR REPLACE FUNCTION guard_watch() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF (NEW.snapshots ? 'runtime' OR NEW.state = 'sealed') AND NOT EXISTS (
        SELECT FROM coverage WHERE batch = NEW.batch AND accepted AND frozen
        AND trace = reference AND NEW.state = 'sealed' AND OLD.state <> 'held'
        AND reports = NEW.snapshots
    ) THEN
        NEW.state := 'held';
        NEW.causes := ARRAY(SELECT DISTINCT unnest(NEW.causes || ARRAY['incomplete']) ORDER BY 1);
    END IF;
    RETURN NEW;
END;
$$;

CREATE FUNCTION resume_trace(p_batch text) RETURNS jsonb LANGUAGE plpgsql AS $$
DECLARE
    result jsonb;
BEGIN
    IF lock_authority(1) THEN
        UPDATE coverage SET reader = gen_random_uuid()
        WHERE batch = p_batch AND NOT frozen
          AND EXISTS (SELECT FROM intakes WHERE batch = p_batch AND state = 'collecting')
        RETURNING jsonb_build_array(reader, jsonb_array_length(trace), checkpoint) INTO result;
    END IF;
    RETURN result;
END;
$$;

CREATE FUNCTION record_event(p_batch text, generation uuid, ordinal integer, previous text,
                             item jsonb, permitted boolean) RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE
    c coverage;
BEGIN
    IF NOT lock_authority(1) THEN
        RETURN false;
    END IF;
    SELECT coverage.* INTO c FROM coverage JOIN intakes USING (batch)
    WHERE batch = p_batch AND reader = generation AND NOT frozen AND state = 'collecting'
      AND jsonb_array_length(trace) = ordinal AND checkpoint = previous;
    IF NOT FOUND THEN
        RETURN false;
    END IF;
    IF permitted IS NOT TRUE OR item IS DISTINCT FROM c.reference->ordinal OR item IS NULL THEN
        PERFORM health_hold(p_batch, ARRAY['incomplete']);
        RETURN false;
    END IF;
    UPDATE coverage SET trace = trace || jsonb_build_array(item),
        checkpoint = CASE WHEN item->>'kind' = 'LIST' THEN checkpoint ELSE item->>'version' END,
        frozen = ordinal + 1 = jsonb_array_length(reference)
    WHERE batch = p_batch;
    RETURN true;
END;
$$;

CREATE FUNCTION finish_trace(p_batch text, generation uuid, evidence jsonb, permitted boolean,
                             evaluated timestamptz) RETURNS text LANGUAGE plpgsql AS $$
DECLARE
    c coverage;
    slot intakes;
BEGIN
    IF NOT lock_authority(1) THEN
        RETURN NULL;
    END IF;
    SELECT * INTO c FROM coverage WHERE batch = p_batch AND reader = generation;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;
    SELECT * INTO slot FROM intakes WHERE batch = p_batch;
    IF slot.state = 'held' THEN
        RETURN 'held';
    END IF;
    IF evidence IS DISTINCT FROM c.reports->'runtime' OR NOT c.frozen OR c.trace <> c.reference
       OR c.checkpoint IS DISTINCT FROM (c.reference->-1)->>'version'
       OR slot.snapshots->'daily' IS DISTINCT FROM c.reports->'daily' THEN
        RETURN health_hold(p_batch, ARRAY['incomplete']);
    END IF;
    IF c.accepted THEN
        RETURN slot.state;
    END IF;
    IF permitted IS NOT TRUE OR isfinite(evaluated) IS NOT TRUE
       OR evaluated < slot.starts OR evaluated >= slot.deadline THEN
        RETURN health_hold(p_batch, ARRAY['incomplete']);
    END IF;
    UPDATE coverage SET accepted = true WHERE batch = p_batch;
    PERFORM health_ingest(p_batch, 'runtime', evidence, evaluated);
    RETURN (SELECT state FROM intakes WHERE batch = p_batch);
END;
$$;
