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
    active jsonb NOT NULL DEFAULT '[]'
);

CREATE TABLE policy_changes (
    batch text PRIMARY KEY REFERENCES batches,
    remaining jsonb NOT NULL
);

CREATE FUNCTION policy_input() RETURNS jsonb LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object('version', p.version, 'policy', p.policy,
                              'day', (p.observed AT TIME ZONE 'UTC')::date,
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
    SELECT CASE WHEN p_category <> 'third-party' THEN intake_eligible(p_batch, p_category)
        ELSE NOT EXISTS (SELECT FROM stopped_episodes WHERE category = p_category)
          AND EXISTS (SELECT FROM policy_changes e, policy_clock p
                      WHERE e.batch = p_batch AND e.remaining <> '[]' AND p.decided = p.version
                        AND p.decision IS NOT NULL AND policy_input()->'parts' <> 'null'::jsonb)
    END
$$;

CREATE FUNCTION apply_policy(expected jsonb, result jsonb) RETURNS text LANGUAGE plpgsql AS $$
DECLARE
    prior policy_clock;
    additions jsonb;
    notice text;
BEGIN
    IF NOT lock_authority(1) THEN
        RETURN 'retired';
    END IF;
    SELECT * INTO prior FROM policy_clock;
    IF NOT FOUND OR expected IS DISTINCT FROM policy_input() THEN
        RETURN 'retry';
    END IF;
    IF expected->'parts' IS NULL OR expected->'parts' = 'null'::jsonb
       OR jsonb_typeof(result->'blocked') IS DISTINCT FROM 'array'
       OR result->'unused' IS DISTINCT FROM '[]'::jsonb THEN
        UPDATE policy_clock SET decision = NULL, decided = version;
        RETURN 'held';
    END IF;
    SELECT coalesce(jsonb_agg(item ORDER BY item), '[]') INTO additions
    FROM jsonb_array_elements(result->'blocked') item
    WHERE NOT EXISTS (SELECT FROM jsonb_array_elements(prior.active) old WHERE old = item);
    UPDATE policy_changes SET remaining = (
        SELECT coalesce(jsonb_agg(item ORDER BY item), '[]') FROM jsonb_array_elements(remaining) item
        WHERE EXISTS (SELECT FROM jsonb_array_elements(result->'blocked') current_item WHERE current_item = item))
    WHERE remaining <> '[]';
    UPDATE attempts SET state = 'retired'
    WHERE state = 'reserved' AND batch IN (SELECT batch FROM policy_changes WHERE remaining = '[]');
    UPDATE policy_clock SET decided = version, decision = result, active = result->'blocked';
    IF additions <> '[]' THEN
        notice := gen_random_uuid()::text;
        INSERT INTO batches VALUES (notice, '[]', '[]', false);
        INSERT INTO policy_changes VALUES (notice, additions);
        PERFORM claim(1, notice, 'third-party');
    END IF;
    RETURN 'evaluated';
END;
$$;
