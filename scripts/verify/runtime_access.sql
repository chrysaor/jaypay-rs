CREATE ROLE adapter LOGIN;
CREATE ROLE reviewer LOGIN;
CREATE ROLE publisher LOGIN;
CREATE ROLE outsider LOGIN;

REVOKE ALL ON SCHEMA public FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA public FROM PUBLIC;
REVOKE EXECUTE ON ALL FUNCTIONS IN SCHEMA public FROM PUBLIC;
ALTER DEFAULT PRIVILEGES REVOKE EXECUTE ON FUNCTIONS FROM PUBLIC;
GRANT USAGE ON SCHEMA public TO adapter, reviewer, publisher, outsider;

CREATE TABLE report_scopes (
    scope text PRIMARY KEY,
    active boolean NOT NULL DEFAULT true
);

INSERT INTO report_scopes(scope) VALUES ('primary'), ('secondary');

CREATE TABLE report_grants (
    scope text REFERENCES report_scopes,
    principal name NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (scope, principal)
);

INSERT INTO report_grants VALUES ('primary', 'reviewer', clock_timestamp() + interval '1 hour');

CREATE TABLE private_reports (
    scope text REFERENCES report_scopes,
    batch text NOT NULL,
    observations jsonb NOT NULL,
    PRIMARY KEY (scope, batch)
);

CREATE FUNCTION append_reports(p_scope text, p_batch text, items jsonb) RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
    IF session_user <> 'adapter' OR p_scope IS DISTINCT FROM 'primary' OR NOT lock_authority(1)
       OR NOT EXISTS (SELECT FROM report_scopes WHERE scope = p_scope AND active)
       OR jsonb_typeof(items) IS DISTINCT FROM 'array' THEN
        RETURN false;
    END IF;
    IF EXISTS (
        SELECT FROM jsonb_array_elements(items) item
        WHERE CASE WHEN jsonb_typeof(item) <> 'object' THEN true ELSE
            NOT intake_strings(jsonb_build_array(item->'target', item->'uid', item->'kind',
                                                   item->'name', item->'containerID', item->'proof'))
            OR item - ARRAY['target','uid','kind','name','containerID','proof'] <> '{}' END
    ) THEN
        RETURN false;
    END IF;
    INSERT INTO private_reports VALUES (p_scope, p_batch, items) ON CONFLICT DO NOTHING;
    RETURN EXISTS (SELECT FROM private_reports WHERE scope = p_scope AND batch = p_batch AND observations = items);
END;
$$;

CREATE FUNCTION read_reports(p_scope text, p_batch text, page_start integer DEFAULT 0, page_size integer DEFAULT 100)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
    IF session_user <> 'reviewer' OR page_start IS NULL OR page_start < 0
       OR page_size IS NULL OR page_size NOT BETWEEN 1 AND 100
       OR current_setting('transaction_isolation') <> 'read committed'
       OR transaction_timestamp() <> statement_timestamp() OR NOT lock_authority(1) THEN
        RETURN NULL;
    END IF;
    IF NOT EXISTS (
        SELECT FROM report_scopes JOIN report_grants USING (scope)
        WHERE scope = p_scope AND active AND principal = session_user AND clock_timestamp() < expires_at
    ) THEN
        RETURN NULL;
    END IF;
    RETURN (
        SELECT jsonb_agg(item ORDER BY position)
        FROM private_reports r,
             jsonb_array_elements(r.observations) WITH ORDINALITY items(item, position)
        WHERE scope = p_scope AND r.batch = p_batch
          AND position > page_start AND position <= page_start::bigint + page_size
    );
END;
$$;

GRANT EXECUTE ON FUNCTION read_reports(text, text, integer, integer) TO reviewer;

CREATE FUNCTION retire_scope(p_scope text) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    IF lock_authority(1) THEN
        UPDATE report_scopes SET active = false WHERE scope = p_scope;
        DELETE FROM report_grants WHERE scope = p_scope;
    END IF;
END;
$$;
