ALTER TABLE intakes ADD COLUMN starts timestamptz;
ALTER TABLE intakes ADD COLUMN fixture_time timestamptz;
ALTER TABLE intakes ADD COLUMN causes text[] NOT NULL DEFAULT '{}';

CREATE FUNCTION health_hold(p_batch text, reasons text[]) RETURNS text LANGUAGE plpgsql AS $$
BEGIN
    UPDATE intakes SET state = 'held',
        causes = ARRAY(SELECT DISTINCT reason FROM unnest(causes || reasons) reason ORDER BY reason)
    WHERE batch = p_batch;
    RETURN 'held';
END;
$$;

CREATE FUNCTION health_open(p_batch text, p_context jsonb, p_expected jsonb,
                            p_starts timestamptz, p_deadline timestamptz) RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE
    slot intakes;
BEGIN
    IF NOT lock_authority(1) THEN
        RETURN false;
    END IF;
    SELECT * INTO slot FROM intakes WHERE batch = p_batch;
    IF FOUND THEN
        IF slot.starts IS DISTINCT FROM p_starts OR slot.deadline IS DISTINCT FROM p_deadline
           OR slot.context IS DISTINCT FROM p_context
           OR (slot.expected @> p_expected AND p_expected @> slot.expected) IS NOT TRUE THEN
            PERFORM health_hold(p_batch, ARRAY['conflict']);
            RETURN false;
        END IF;
        RETURN true;
    END IF;
    IF isfinite(p_starts) IS NOT TRUE OR p_starts >= p_deadline
       OR NOT open_intake(1, p_batch, p_context, p_expected, p_deadline) THEN
        RETURN false;
    END IF;
    UPDATE intakes SET starts = p_starts WHERE batch = p_batch;
    RETURN true;
END;
$$;

CREATE FUNCTION health_tick(p_batch text, at_time timestamptz) RETURNS text LANGUAGE plpgsql AS $$
DECLARE
    slot intakes;
    missing text[];
BEGIN
    IF NOT lock_authority(1) OR isfinite(at_time) IS NOT TRUE THEN
        RETURN NULL;
    END IF;
    UPDATE intakes SET fixture_time = greatest(fixture_time, at_time)
    WHERE batch = p_batch AND starts IS NOT NULL
    RETURNING * INTO slot;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;
    IF slot.fixture_time >= slot.deadline AND slot.state <> 'sealed' THEN
        missing := ARRAY(SELECT 'missing_' || source FROM unnest(ARRAY['daily', 'runtime']) source
                         WHERE NOT slot.snapshots ? source);
        IF cardinality(missing) > 0 THEN
            RETURN health_hold(p_batch, missing);
        END IF;
    END IF;
    RETURN slot.state;
END;
$$;

CREATE FUNCTION health_time(value text) RETURNS timestamptz LANGUAGE sql STABLE AS $$
    SELECT CASE WHEN value ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}([.][0-9]+)?(Z|[+-][0-9]{2}:[0-9]{2})$'
                 AND pg_input_is_valid(value, 'timestamptz') THEN value::timestamptz END;
$$;

CREATE FUNCTION health_ingest(p_batch text, p_source text, p_snapshot jsonb, at_time timestamptz)
RETURNS text LANGUAGE plpgsql AS $$
DECLARE
    slot intakes;
    state_before text;
    reasons text[] := '{}';
    evidence jsonb;
    created timestamptz;
BEGIN
    state_before := health_tick(p_batch, at_time);
    IF state_before IS NULL THEN
        RETURN NULL;
    END IF;
    SELECT fixture_time INTO at_time FROM intakes WHERE batch = p_batch;
    PERFORM ingest(1, p_batch, p_source, p_snapshot->'binding', p_snapshot, at_time);
    SELECT * INTO slot FROM intakes WHERE batch = p_batch;
    IF state_before = 'sealed' AND slot.state = 'sealed' THEN
        RETURN 'sealed';
    END IF;
    IF p_source IS NULL OR p_source NOT IN ('daily', 'runtime')
       OR p_snapshot->>'batch' IS DISTINCT FROM p_batch OR p_snapshot->>'source' IS DISTINCT FROM p_source
       OR p_snapshot->'binding' IS DISTINCT FROM slot.context THEN
        RETURN health_hold(p_batch, ARRAY['conflict']);
    END IF;
    IF slot.snapshots->p_source IS NULL THEN
        RETURN health_hold(p_batch, ARRAY['invalid_reports']);
    END IF;
    reasons := reasons || ARRAY(
        SELECT CASE WHEN code IN ('missing_reports', 'db_errors', 'scanner_errors', 'invalid_reports', 'denied',
                                  'unresolved', 'unexpected', 'ambiguous', 'incomplete', 'unmatched', 'unused')
                    THEN code WHEN gap LIKE '["unused",%' THEN 'unused' ELSE 'unknown' END
        FROM jsonb_array_elements_text(CASE WHEN intake_strings(p_snapshot->'gaps')
                                            THEN p_snapshot->'gaps' ELSE '[]' END) gap,
             LATERAL (SELECT split_part(gap, ':', 1) AS code) classified
    );
    IF state_before = 'sealed' THEN
        RETURN health_hold(p_batch, array_append(reasons, 'conflict'));
    END IF;
    IF slot.state = 'held' AND (slot.snapshots->p_source @> p_snapshot
                               AND p_snapshot @> (slot.snapshots->p_source)) IS NOT TRUE THEN
        reasons := array_append(reasons, 'conflict');
    END IF;
    IF (at_time AT TIME ZONE 'UTC')::date <> (slot.context->>'date')::date THEN
        reasons := array_append(reasons, 'policy_date');
    END IF;
    IF slot.snapshots->p_source->'gaps' = '[]'
       AND slot.snapshots->p_source->'covered' <> canonical_evidence(slot.expected->p_source) THEN
        reasons := array_append(reasons, 'missing_reports');
    END IF;
    FOR evidence IN
        SELECT snap->'metadata'->target
        FROM jsonb_each(slot.snapshots) AS sources(source, snap), jsonb_array_elements_text(snap->'covered') target
    LOOP
        created := health_time(evidence->>'created');
        IF created IS NULL OR created < slot.starts OR created > at_time THEN
            reasons := array_append(reasons, 'stale_report');
        END IF;
        IF evidence->'db'->'Version' IS DISTINCT FROM '2'::jsonb
           OR (health_time(evidence->'db'->>'UpdatedAt') <= created
               AND at_time < health_time(evidence->'db'->>'NextUpdate')) IS NOT TRUE THEN
            reasons := array_append(reasons, 'db_errors');
        END IF;
    END LOOP;
    IF cardinality(reasons) > 0 THEN
        RETURN health_hold(p_batch, reasons);
    END IF;
    IF slot.state = 'held' AND cardinality(slot.causes) = 0 THEN
        RETURN health_hold(p_batch, ARRAY['unknown']);
    END IF;
    RETURN slot.state;
END;
$$;
