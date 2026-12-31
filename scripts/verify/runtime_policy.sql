CREATE TABLE policy_clock (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    scope jsonb NOT NULL,
    batch text NOT NULL REFERENCES intakes,
    observed timestamptz NOT NULL,
    policy text NOT NULL,
    granted boolean NOT NULL,
    version bigint NOT NULL DEFAULT 1,
    decided bigint,
    decision jsonb,
    categories jsonb NOT NULL DEFAULT '{}',
    active jsonb NOT NULL DEFAULT '[]'
);

CREATE TABLE policy_changes (
    batch text PRIMARY KEY REFERENCES batches,
    category text NOT NULL CHECK (category IN ('release', 'third-party')),
    remaining jsonb NOT NULL
);

CREATE FUNCTION policy_input() RETURNS jsonb LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object('version', p.version, 'policy', p.policy,
                              'day', (p.observed AT TIME ZONE 'UTC')::date,
                              'release', i.context->'release', 'dependencies', i.context->'dependencies',
                              'references', i.context->'references',
                              'parts', CASE WHEN p.granted AND i.state = 'sealed'
        AND (i.context->'scope') - 'run' = p.scope
        AND i.context->>'date' = (p.observed AT TIME ZONE 'UTC')::date::text
        AND p.observed >= i.fixture_time AND p.observed < i.deadline
        AND c.accepted AND c.frozen AND c.reports = i.snapshots AND c.trace = c.reference
        AND part_snapshot(i, 'daily') = i.snapshots->'daily'
        AND part_snapshot(i, 'runtime') = i.snapshots->'runtime'
        AND NOT EXISTS (
            SELECT FROM scan_parts s WHERE s.batch = i.batch AND (
                s.evidence->'receipt' IS DISTINCT FROM i.context->'receipts'->s.source->s.target
                OR (health_time(s.evidence->'metadata'->'db'->>'NextUpdate') > p.observed) IS NOT TRUE))
        THEN (SELECT jsonb_agg(to_jsonb(s) - 'batch' ORDER BY source, target)
              FROM scan_parts s WHERE s.batch = i.batch) END)
    FROM policy_clock p JOIN intakes i USING (batch) LEFT JOIN coverage c USING (batch)
$$;

ALTER FUNCTION eligible(text, text) RENAME TO intake_eligible;

CREATE FUNCTION eligible(p_batch text, p_category text) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT CASE WHEN p_category IN ('health', 'inventory') THEN intake_eligible(p_batch, p_category)
        ELSE NOT EXISTS (SELECT FROM stopped_episodes WHERE category = p_category)
          AND EXISTS (SELECT FROM policy_changes e, policy_clock p
                      WHERE e.batch = p_batch AND e.category = p_category AND e.remaining <> '[]'
                        AND p.decided = p.version AND p.decision IS NOT NULL
                        AND policy_input()->'parts' <> 'null'::jsonb
                        AND NOT EXISTS (SELECT FROM jsonb_array_elements(e.remaining) item
                                        WHERE p.decision->'held' ? (item->>0)))
    END
$$;

CREATE FUNCTION apply_policy(expected jsonb, result jsonb) RETURNS text LANGUAGE plpgsql AS $$
DECLARE
    prior policy_clock;
    current_categories jsonb;
    gaps jsonb;
    current_active jsonb;
    additions record;
    split record;
    notice text;
BEGIN
    IF NOT lock_authority(1) THEN
        RETURN 'retired';
    END IF;
    SELECT * INTO prior FROM policy_clock;
    IF NOT FOUND OR expected IS DISTINCT FROM policy_input() THEN
        RETURN 'retry';
    END IF;
    IF prior.decided IS DISTINCT FROM prior.version THEN
        UPDATE attempts SET state = 'retired'
        WHERE state = 'reserved' AND batch IN (SELECT batch FROM policy_changes);
    END IF;
    IF expected->'parts' IS NULL OR expected->'parts' = 'null'::jsonb
       OR jsonb_typeof(result->'blocked') IS DISTINCT FROM 'array'
       OR NOT intake_strings(result->'held') OR result->'unused' IS DISTINCT FROM '[]'::jsonb THEN
        UPDATE policy_clock SET decision = NULL, decided = version;
        RETURN 'held';
    END IF;
    SELECT coalesce(jsonb_object_agg(target, CASE WHEN expected->'release' ? target THEN 'release'
                                                 ELSE 'third-party' END), '{}')
    INTO current_categories
    FROM (SELECT DISTINCT part->>'target' AS target FROM jsonb_array_elements(expected->'parts') part) targets
    WHERE (expected->'release' ? target) <> (expected->'dependencies' ? target);
    SELECT canonical_evidence(result->'held' || coalesce(jsonb_agg(target), '[]')) INTO gaps
    FROM jsonb_object_keys(current_categories || prior.categories) target
    WHERE current_categories->target IS DISTINCT FROM (current_categories || prior.categories)->target
       OR (current_categories->>target = 'release'
           AND jsonb_typeof(expected->'references'->target) IS DISTINCT FROM 'object');

    SELECT coalesce(jsonb_agg(item ORDER BY item), '[]') INTO current_active
    FROM (
        SELECT item FROM jsonb_array_elements(result->'blocked') item
        WHERE current_categories ? (item->>0) AND NOT gaps ? (item->>0)
        UNION
        SELECT item FROM jsonb_array_elements(prior.active) item WHERE gaps ? (item->>0)
    ) present;
    UPDATE policy_changes SET remaining = (
        SELECT coalesce(jsonb_agg(item ORDER BY item), '[]') FROM jsonb_array_elements(remaining) item
        WHERE EXISTS (SELECT FROM jsonb_array_elements(current_active) live WHERE live = item))
    WHERE remaining <> '[]';
    UPDATE attempts SET state = 'retired'
    WHERE state = 'reserved' AND batch IN (SELECT batch FROM policy_changes WHERE remaining = '[]');
    UPDATE policy_clock SET decided = version, decision = result || jsonb_build_object('held', gaps),
        categories = current_categories || prior.categories, active = current_active;
    FOR split IN
        SELECT e.batch, e.category,
               jsonb_agg(item ORDER BY item) FILTER (WHERE gaps ? (item->>0)) AS waiting,
               jsonb_agg(item ORDER BY item) FILTER (WHERE NOT gaps ? (item->>0)) AS ready
        FROM policy_changes e, jsonb_array_elements(e.remaining) item
        WHERE NOT EXISTS (SELECT FROM attempts a WHERE a.batch = e.batch AND provider = 'discord'
                          AND state IN ('dispatching', 'confirmed'))
        GROUP BY e.batch
        HAVING bool_or(gaps ? (item->>0)) AND bool_or(NOT gaps ? (item->>0))
    LOOP
        UPDATE policy_changes SET remaining = split.ready WHERE batch = split.batch;
        notice := gen_random_uuid()::text;
        INSERT INTO batches VALUES (notice, '[]', '[]', false);
        INSERT INTO policy_changes VALUES (notice, split.category, split.waiting);
    END LOOP;
    FOR additions IN
        SELECT current_categories->>(item->>0) AS kind, jsonb_agg(item ORDER BY item) AS items
        FROM jsonb_array_elements(current_active) item
        WHERE NOT EXISTS (SELECT FROM jsonb_array_elements(prior.active) old WHERE old = item)
        GROUP BY kind
    LOOP
        notice := gen_random_uuid()::text;
        INSERT INTO batches VALUES (notice, '[]', '[]', false);
        INSERT INTO policy_changes VALUES (notice, additions.kind, additions.items);
        PERFORM claim(1, notice, additions.kind);
    END LOOP;
    RETURN 'evaluated';
END;
$$;
