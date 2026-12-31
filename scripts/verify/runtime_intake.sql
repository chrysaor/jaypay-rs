CREATE TABLE intakes (
    batch text PRIMARY KEY,
    context jsonb NOT NULL,
    expected jsonb NOT NULL,
    deadline timestamptz NOT NULL,
    state text NOT NULL DEFAULT 'collecting' CHECK (state IN ('collecting', 'sealed', 'held')),
    snapshots jsonb NOT NULL DEFAULT '{}',
    findings jsonb NOT NULL DEFAULT '[]',
    inventory jsonb NOT NULL DEFAULT '[]'
);

CREATE TABLE stopped_episodes (category text PRIMARY KEY);

CREATE OR REPLACE FUNCTION plan(p_epoch integer, p_batch text, p_evidence jsonb, p_complete boolean)
RETURNS boolean LANGUAGE sql AS $$
    SELECT false;
$$;

CREATE FUNCTION stop_episode(p_epoch integer, p_category text) RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
    IF NOT lock_authority(p_epoch) OR p_category IS NULL
       OR p_category NOT IN ('release', 'third-party', 'health', 'inventory') THEN
        RETURN false;
    END IF;
    INSERT INTO stopped_episodes VALUES (p_category) ON CONFLICT DO NOTHING;
    RETURN true;
END;
$$;

CREATE OR REPLACE FUNCTION eligible(p_batch text, p_category text) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT NOT EXISTS (SELECT FROM stopped_episodes WHERE category = p_category)
       AND EXISTS (
          SELECT FROM intakes WHERE batch = p_batch
            AND CASE p_category
                WHEN 'health' THEN state = 'held'
                WHEN 'inventory' THEN inventory <> '[]'
                ELSE state = 'sealed' AND EXISTS (
                    SELECT FROM jsonb_array_elements(findings) AS item
                    WHERE p_category = CASE WHEN context->'release' ? (item->>0)
                                            THEN 'release' ELSE 'third-party' END
                )
            END
       );
$$;

CREATE FUNCTION intake_strings(items jsonb) RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE WHEN jsonb_typeof(items) = 'array' THEN canonical_evidence(items) @> items ELSE false END;
$$;

CREATE FUNCTION open_intake(p_epoch integer, p_batch text, p_context jsonb, p_expected jsonb, p_deadline timestamptz)
RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE
    current_batch intakes;
BEGIN
    IF NOT lock_authority(p_epoch) OR p_batch IS NULL OR p_batch ~ '^[[:space:]]|[[:space:]]$|^$' THEN
        RETURN false;
    END IF;
    SELECT * INTO current_batch FROM intakes WHERE batch = p_batch;
    IF FOUND THEN
        IF current_batch.context IS DISTINCT FROM p_context OR current_batch.deadline IS DISTINCT FROM p_deadline
           OR (current_batch.expected @> p_expected AND p_expected @> current_batch.expected) IS NOT TRUE THEN
            UPDATE intakes SET state = 'held' WHERE batch = p_batch;
            RETURN false;
        END IF;
        RETURN current_batch.state <> 'held';
    END IF;
    IF NOT intake_strings(jsonb_build_array(p_context->'repository', p_context->'approved', p_context->'policy'))
       OR p_context->>'date' IS NULL OR p_context->>'date' !~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}$'
       OR NOT pg_input_is_valid(p_context->>'date', 'date')
       OR NOT intake_strings(p_context->'environments') OR p_context->'environments' = '[]'
       OR jsonb_typeof(p_context->'catalog') IS DISTINCT FROM 'array'
       OR jsonb_typeof(p_context->'references') IS DISTINCT FROM 'object'
       OR NOT intake_strings(p_context->'release') OR NOT intake_strings(p_context->'dependencies')
       OR NOT intake_strings(p_expected->'daily') OR NOT intake_strings(p_expected->'runtime')
       OR NOT ((p_context->'release' || (p_context->'dependencies')) @> (p_expected->'daily' || (p_expected->'runtime')))
       OR p_expected - 'daily' - 'runtime' <> '{}' OR isfinite(p_deadline) IS NOT TRUE THEN
        RETURN false;
    END IF;
    INSERT INTO batches VALUES (p_batch, '[]', '[]', false);
    INSERT INTO intakes (batch, context, expected, deadline) VALUES (p_batch, p_context, p_expected, p_deadline);
    RETURN true;
END;
$$;

CREATE FUNCTION expire_intake(p_epoch integer, p_batch text) RETURNS text LANGUAGE plpgsql AS $$
BEGIN
    IF NOT lock_authority(p_epoch) THEN
        RETURN NULL;
    END IF;
    UPDATE intakes SET state = 'held'
    WHERE batch = p_batch AND state = 'collecting' AND deadline <= clock_timestamp();
    RETURN (SELECT state FROM intakes WHERE batch = p_batch);
END;
$$;

CREATE FUNCTION ingest(p_epoch integer, p_batch text, p_source text, p_context jsonb, p_snapshot jsonb,
                       at_time timestamptz DEFAULT NULL)
RETURNS text LANGUAGE plpgsql AS $$
DECLARE
    intake intakes;
    snapshot jsonb;
    valid_rows jsonb;
    unlisted jsonb;
    hold boolean;
BEGIN
    IF NOT lock_authority(p_epoch) THEN
        RETURN NULL;
    END IF;
    SELECT * INTO intake FROM intakes WHERE batch = p_batch;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;
    IF p_source IS NULL OR p_source NOT IN ('daily', 'runtime') OR p_context IS DISTINCT FROM intake.context
       OR p_snapshot->>'batch' IS DISTINCT FROM p_batch
       OR p_snapshot->>'source' IS DISTINCT FROM p_source OR p_snapshot->'binding' IS DISTINCT FROM p_context THEN
        UPDATE intakes SET state = 'held' WHERE batch = p_batch;
        RETURN 'held';
    END IF;
    hold := intake.state = 'held' OR p_snapshot->'history_complete' IS DISTINCT FROM 'true'
        OR (intake.state = 'collecting' AND coalesce(at_time, clock_timestamp()) >= intake.deadline);
    IF NOT intake_strings(p_snapshot->'covered') OR NOT intake_strings(p_snapshot->'gaps')
       OR NOT intake_strings(p_snapshot->'inventory')
       OR jsonb_typeof(p_snapshot->'findings') IS DISTINCT FROM 'array' THEN
        UPDATE intakes SET state = 'held' WHERE batch = p_batch;
        RETURN 'held';
    END IF;
    hold := hold OR jsonb_typeof(p_snapshot->'metadata') IS DISTINCT FROM 'object' OR EXISTS (
        SELECT FROM jsonb_array_elements_text(p_snapshot->'covered') AS target
        WHERE jsonb_typeof(p_snapshot->'metadata'->target->'db') IS DISTINCT FROM 'object'
           OR NOT intake_strings(jsonb_build_array(p_snapshot->'metadata'->target->'created',
                                                    p_snapshot->'metadata'->target->'scanner'))
    );
    WITH checked AS (
        SELECT item, CASE WHEN intake_strings(item) THEN jsonb_array_length(item) = 3
                          AND intake.expected->p_source ? (item->>0) ELSE false END AS valid
        FROM jsonb_array_elements(p_snapshot->'findings') AS item
    )
    SELECT coalesce(jsonb_agg(DISTINCT item ORDER BY item) FILTER (WHERE valid), '[]'),
           hold OR count(*) FILTER (WHERE NOT valid) > 0
    INTO valid_rows, hold FROM checked;

    SELECT coalesce(jsonb_agg(DISTINCT item ORDER BY item), '[]') INTO unlisted
    FROM jsonb_array_elements(p_snapshot->'inventory') AS item
    WHERE p_source = 'runtime' AND p_snapshot->'history_complete' = 'true'
      AND NOT (intake.context->'release' ? (item #>> '{}') OR intake.context->'dependencies' ? (item #>> '{}'));
    snapshot := p_snapshot || jsonb_build_object('findings', valid_rows,
        'covered', canonical_evidence(p_snapshot->'covered'), 'gaps', canonical_evidence(p_snapshot->'gaps'),
        'inventory', canonical_evidence(p_snapshot->'inventory'));
    hold := hold OR snapshot->'gaps' <> '[]' OR snapshot->'inventory' <> unlisted
        OR snapshot->'covered' <> canonical_evidence(intake.expected->p_source)
        OR (intake.snapshots ? p_source AND intake.snapshots->p_source <> snapshot);
    IF NOT (intake.snapshots ? p_source) THEN
        intake.snapshots := intake.snapshots || jsonb_build_object(p_source, snapshot);
        intake.inventory := canonical_evidence(intake.inventory || unlisted);
    END IF;
    SELECT coalesce(jsonb_agg(DISTINCT item ORDER BY item), '[]') INTO intake.findings
    FROM jsonb_array_elements(intake.findings || valid_rows) AS item;
    intake.state := CASE WHEN hold THEN 'held' WHEN intake.snapshots ?& ARRAY['daily','runtime']
                         THEN 'sealed' ELSE 'collecting' END;
    UPDATE intakes SET state = intake.state, snapshots = intake.snapshots, findings = intake.findings,
        inventory = intake.inventory
    WHERE batch = p_batch RETURNING state INTO intake.state;
    RETURN intake.state;
END;
$$;
