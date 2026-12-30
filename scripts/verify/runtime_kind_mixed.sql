ALTER TABLE inventory_proofs ADD COLUMN approved jsonb NOT NULL;
ALTER TABLE inventory_proofs ADD COLUMN evaluated timestamptz NOT NULL;
REVOKE EXECUTE ON FUNCTION record_inventory FROM adapter;

CREATE FUNCTION submit_mixed(source_name text, evidence jsonb, observed jsonb)
RETURNS text LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
    proof inventory_proofs;
    targets jsonb;
BEGIN
    IF NOT lock_authority(1) THEN RETURN NULL; END IF;
    SELECT p.* INTO proof FROM inventory_proofs p JOIN report_scopes s USING (scope)
      JOIN intakes i USING (batch)
      WHERE batch = 'lab' AND s.active AND p.scope = i.context->>'scope';
    IF NOT FOUND THEN RETURN NULL; END IF;
    IF proof.disputed OR source_name IS NULL OR source_name NOT IN ('daily','runtime')
       OR evidence IS DISTINCT FROM proof.approved->source_name
       OR observed IS DISTINCT FROM (CASE WHEN source_name = 'runtime' THEN proof.observations ELSE '[]'::jsonb END) THEN
        UPDATE inventory_proofs SET disputed = true WHERE batch = 'lab';
        RETURN health_hold('lab', ARRAY['conflict']);
    END IF;
    IF source_name = 'runtime' THEN
        IF NOT append_reports(proof.scope, 'lab', observed) THEN
            RETURN health_hold('lab', ARRAY['denied']);
        END IF;
        SELECT jsonb_agg(DISTINCT item->>'target' ORDER BY item->>'target')
          INTO targets FROM jsonb_array_elements(observed) item;
        evidence := jsonb_set(evidence, '{inventory}', targets);
    END IF;
    RETURN health_ingest('lab', source_name, evidence, proof.evaluated);
END;
$$;

CREATE FUNCTION read_mixed() RETURNS jsonb
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    IF read_reports('primary','lab') IS NULL THEN RETURN NULL; END IF;
    RETURN (SELECT jsonb_build_object('environments', context->'environments',
                'targets', snapshots->'runtime'->'covered', 'findings', findings, 'inventory', inventory)
            FROM intakes WHERE batch = 'lab' AND context->>'scope' = 'primary');
END;
$$;

CREATE FUNCTION mixed_active() RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT FROM inventory_proofs p JOIN report_scopes s USING (scope)
                   JOIN intakes i USING (batch) WHERE batch = 'lab' AND s.active AND p.scope = i.context->>'scope');
$$;

CREATE FUNCTION reserve_mixed(kind text) RETURNS jsonb
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
    attempt uuid;
BEGIN
    IF NOT lock_authority(1) OR NOT mixed_active()
       OR kind NOT IN ('third-party','health') OR NOT eligible('lab', kind) THEN RETURN NULL; END IF;
    SELECT id INTO attempt FROM attempts WHERE epoch = 1 AND batch = 'lab'
        AND category = kind AND state = 'reserved';
    IF NOT FOUND THEN
        attempt := claim(1, 'lab', kind);
        UPDATE attempts SET projection = jsonb_build_object(
            'count', CASE WHEN kind = 'health' THEN 1 ELSE
                        (SELECT jsonb_array_length(findings) FROM intakes WHERE batch = 'lab') END,
            'link', 'https://private.invalid/scan'
        ) WHERE id = attempt;
    END IF;
    RETURN (SELECT jsonb_build_object('id', id, 'destination', destination, 'message', projection)
            FROM attempts WHERE id = attempt);
END;
$$;

CREATE FUNCTION dispatch_mixed(attempt uuid) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    IF NOT lock_authority(1) OR NOT mixed_active() OR NOT EXISTS (
        SELECT FROM attempts WHERE batch = 'lab' AND id = attempt AND category IN ('third-party','health')
    ) THEN RETURN false; END IF;
    RETURN dispatch(1, attempt);
END;
$$;

GRANT EXECUTE ON FUNCTION submit_mixed TO adapter;
GRANT EXECUTE ON FUNCTION read_mixed TO reviewer;
GRANT EXECUTE ON FUNCTION reserve_mixed, dispatch_mixed TO publisher;
