CREATE TABLE scan_parts (
    batch text REFERENCES coverage,
    source text NOT NULL,
    target text NOT NULL,
    evidence jsonb NOT NULL,
    PRIMARY KEY (batch, source, target)
);

CREATE FUNCTION record_part(p_batch text, p_source text, p_target text, part jsonb, failure text)
RETURNS text LANGUAGE plpgsql AS $$
DECLARE
    slot intakes;
    prior jsonb;
BEGIN
    IF NOT lock_authority(1) THEN
        RETURN NULL;
    END IF;
    SELECT * INTO slot FROM intakes WHERE batch = p_batch;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;
    IF failure IS NOT NULL THEN
        RETURN health_hold(p_batch, ARRAY[failure]);
    END IF;
    IF (slot.expected->p_source ? p_target) IS NOT TRUE OR part IS NULL
       OR slot.context->'receipts'->p_source->p_target IS DISTINCT FROM part->'receipt'
       OR part->'receipt' IS NULL OR jsonb_typeof(part->'findings') IS DISTINCT FROM 'array'
       OR jsonb_typeof(part->'metadata') IS DISTINCT FROM 'object' THEN
        RETURN health_hold(p_batch, ARRAY['invalid_reports']);
    END IF;
    SELECT evidence INTO prior FROM scan_parts
    WHERE batch = p_batch AND source = p_source AND target = p_target;
    IF FOUND THEN
        IF prior <> part THEN
            RETURN health_hold(p_batch, ARRAY['conflict']);
        END IF;
        RETURN slot.state;
    END IF;
    INSERT INTO scan_parts VALUES (p_batch, p_source, p_target, part);
    RETURN slot.state;
END;
$$;

CREATE FUNCTION part_snapshot(slot intakes, p_source text) RETURNS jsonb LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object(
        'batch', slot.batch, 'binding', slot.context, 'source', p_source, 'history_complete', true,
        'gaps', '[]'::jsonb, 'inventory', '[]'::jsonb,
        'covered', jsonb_agg(target ORDER BY target),
        'metadata', jsonb_object_agg(target, evidence->'metadata'),
        'findings', (SELECT coalesce(jsonb_agg(DISTINCT item ORDER BY item), '[]'::jsonb)
                     FROM scan_parts, jsonb_array_elements(evidence->'findings') item
                     WHERE batch = slot.batch AND source = p_source))
    FROM scan_parts WHERE batch = slot.batch AND source = p_source;
$$;

CREATE FUNCTION finish_multi(p_batch text, generation uuid, permitted boolean, evaluated timestamptz)
RETURNS text LANGUAGE plpgsql AS $$
DECLARE
    slot intakes;
    c coverage;
    daily jsonb;
    runtime jsonb;
BEGIN
    IF NOT lock_authority(1) THEN
        RETURN NULL;
    END IF;
    SELECT * INTO c FROM coverage WHERE batch = p_batch AND reader = generation;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;
    SELECT * INTO slot FROM intakes WHERE batch = p_batch;
    IF slot.state = 'sealed' THEN
        RETURN slot.state;
    END IF;
    IF permitted IS NOT TRUE THEN
        RETURN health_hold(p_batch, ARRAY['denied']);
    END IF;
    IF NOT c.frozen OR c.trace <> c.reference THEN
        RETURN health_tick(p_batch, evaluated);
    END IF;
    IF slot.context->'unlisted' IS DISTINCT FROM '[]'::jsonb THEN
        UPDATE intakes SET inventory = slot.context->'unlisted' WHERE batch = p_batch;
        RETURN health_hold(p_batch, ARRAY['unlisted']);
    END IF;
    IF slot.state = 'held' THEN
        RETURN 'held';
    END IF;
    daily := part_snapshot(slot, 'daily');
    runtime := part_snapshot(slot, 'runtime');
    IF daily->'covered' IS DISTINCT FROM slot.expected->'daily'
       OR runtime->'covered' IS DISTINCT FROM slot.expected->'runtime' THEN
        IF evaluated >= slot.deadline THEN
            RETURN health_hold(p_batch, ARRAY['missing_reports']);
        END IF;
        RETURN 'collecting';
    END IF;
    IF EXISTS (
        SELECT FROM jsonb_each(daily->'metadata') d
        JOIN jsonb_each(runtime->'metadata') r USING (key)
        WHERE d.value->'evidence' IS DISTINCT FROM r.value->'evidence'
    ) THEN
        RETURN health_hold(p_batch, ARRAY['conflict']);
    END IF;
    UPDATE coverage SET reports = jsonb_build_object('daily', daily, 'runtime', runtime)
    WHERE batch = p_batch;
    IF health_ingest(p_batch, 'daily', daily, evaluated) IS DISTINCT FROM 'collecting' THEN
        RETURN health_hold(p_batch, ARRAY['incomplete']);
    END IF;
    RETURN finish_trace(p_batch, generation, runtime, permitted, evaluated);
END;
$$;
