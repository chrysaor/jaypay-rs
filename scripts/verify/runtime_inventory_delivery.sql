-- Only the setup broker registers the normalized proof for a trusted slot.
CREATE TABLE inventory_proofs (
    batch text PRIMARY KEY REFERENCES intakes,
    scope text NOT NULL REFERENCES report_scopes CHECK (scope = 'primary'),
    observations jsonb NOT NULL,
    disputed boolean NOT NULL DEFAULT false
);

CREATE FUNCTION record_inventory(p_batch text, p_observations jsonb, p_snapshot jsonb, at_time timestamptz)
RETURNS text LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
    proof inventory_proofs;
    targets jsonb;
    result text;
BEGIN
    IF NOT lock_authority(1) THEN RETURN NULL; END IF;
    SELECT p.* INTO proof FROM inventory_proofs p JOIN report_scopes s USING (scope)
    WHERE p.batch = p_batch AND s.active;
    IF NOT FOUND THEN RETURN NULL; END IF;
    IF proof.scope IS DISTINCT FROM (SELECT context->>'scope' FROM intakes WHERE batch = p_batch)
       OR p_observations IS DISTINCT FROM proof.observations
       OR p_snapshot - ARRAY['batch','binding','source','history_complete','inventory','gaps',
                             'covered','metadata','findings'] <> '{}'
       OR p_snapshot->'covered' IS DISTINCT FROM '[]'::jsonb
       OR p_snapshot->'findings' IS DISTINCT FROM '[]'::jsonb
       OR p_snapshot->'metadata' IS DISTINCT FROM '{}'::jsonb
       OR NOT intake_strings(p_snapshot->'gaps')
       OR (p_snapshot->'gaps' <@ '["unresolved","incomplete","db_errors","scanner_errors","denied"]'::jsonb)
          IS NOT TRUE
       OR p_snapshot->'inventory' IS DISTINCT FROM '[]'::jsonb
       OR p_snapshot->>'source' IS DISTINCT FROM 'runtime'
       OR p_snapshot->>'batch' IS DISTINCT FROM p_batch
       OR p_snapshot->'binding' IS DISTINCT FROM (SELECT context FROM intakes WHERE batch = p_batch)
       OR p_snapshot->'history_complete' IS DISTINCT FROM 'true'::jsonb THEN
        UPDATE inventory_proofs SET disputed = true WHERE batch = p_batch;
        RETURN health_hold(p_batch, ARRAY['conflict']);
    END IF;
    IF proof.disputed THEN RETURN 'held'; END IF;
    IF NOT append_reports(proof.scope, p_batch, p_observations) THEN
        UPDATE inventory_proofs SET disputed = true WHERE batch = p_batch;
        RETURN health_hold(p_batch, ARRAY['denied']);
    END IF;
    SELECT coalesce(jsonb_agg(DISTINCT item->>'target' ORDER BY item->>'target'), '[]')
    INTO targets FROM jsonb_array_elements(p_observations) AS item;
    result := health_ingest(p_batch, 'runtime', p_snapshot || jsonb_build_object('inventory', targets), at_time);
    IF result IS NULL OR targets IS DISTINCT FROM (SELECT inventory FROM intakes WHERE batch = p_batch) THEN
        UPDATE inventory_proofs SET disputed = true WHERE batch = p_batch;
        RETURN health_hold(p_batch, ARRAY['invalid_reports']);
    END IF;
    RETURN result;
END;
$$;

CREATE FUNCTION inventory_denied(p_batch text) RETURNS text
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    IF lock_authority(1) AND EXISTS (
        SELECT FROM inventory_proofs p JOIN report_scopes s USING (scope)
        WHERE p.batch = p_batch AND s.active
    ) THEN
        RETURN health_hold(p_batch, ARRAY['denied']);
    END IF;
    RETURN NULL;
END;
$$;

CREATE FUNCTION can_publish_inventory(p_batch text) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT eligible(p_batch, 'inventory') AND EXISTS (
        SELECT FROM inventory_proofs p JOIN report_scopes s USING (scope)
        JOIN private_reports r USING (scope, batch)
        WHERE p.batch = p_batch AND s.active
          AND p.scope = (SELECT context->>'scope' FROM intakes WHERE batch = p_batch)
          AND NOT p.disputed AND p.observations = r.observations
    );
$$;

ALTER TABLE attempts ADD COLUMN projection jsonb;

CREATE FUNCTION reserve_inventory(p_batch text) RETURNS jsonb
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
    attempt uuid;
BEGIN
    IF NOT lock_authority(1) OR NOT can_publish_inventory(p_batch) THEN RETURN NULL; END IF;
    SELECT id INTO attempt FROM attempts
    WHERE epoch = 1 AND category = 'inventory' AND batch = p_batch AND state = 'reserved';
    IF NOT FOUND THEN
        attempt := claim(1, p_batch, 'inventory');
        UPDATE attempts SET projection = jsonb_build_object(
            'count', (SELECT jsonb_array_length(inventory) FROM intakes WHERE batch = p_batch),
            'link', 'https://private.invalid/inventory'
        ) WHERE id = attempt;
    END IF;
    RETURN (SELECT jsonb_build_object('id', id, 'destination', destination, 'message', projection)
            FROM attempts WHERE id = attempt);
END;
$$;

CREATE FUNCTION dispatch_inventory(attempt uuid) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    IF NOT lock_authority(1) OR NOT EXISTS (
        SELECT FROM attempts WHERE id = attempt AND category = 'inventory' AND can_publish_inventory(batch)
    ) THEN RETURN false; END IF;
    RETURN dispatch(1, attempt);
END;
$$;

GRANT EXECUTE ON FUNCTION record_inventory, inventory_denied TO adapter;
GRANT EXECUTE ON FUNCTION reserve_inventory, dispatch_inventory TO publisher;
