CREATE TABLE authority (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    epoch integer NOT NULL CHECK (epoch > 0)
);

INSERT INTO authority (epoch) VALUES (1);

CREATE TABLE batches (
    batch text PRIMARY KEY,
    initial_evidence jsonb NOT NULL,
    evidence jsonb NOT NULL,
    held boolean NOT NULL
);

CREATE TABLE attempts (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    epoch integer NOT NULL,
    batch text NOT NULL REFERENCES batches,
    category text NOT NULL CHECK (category IN ('release', 'third-party', 'health', 'inventory')),
    state text NOT NULL DEFAULT 'reserved' CHECK (state IN ('reserved', 'dispatching', 'confirmed', 'retired')),
    provider text NOT NULL CHECK (provider IN ('github', 'discord')),
    destination text GENERATED ALWAYS AS (CASE provider WHEN 'github' THEN 'repo' ELSE 'alerts' END) STORED,
    receipt text,
    CHECK ((state = 'confirmed') = (receipt IS NOT NULL)),
    UNIQUE (provider, destination, receipt)
);

CREATE UNIQUE INDEX active_notice ON attempts (category, (CASE WHEN provider = 'discord' THEN batch END))
    NULLS NOT DISTINCT WHERE state <> 'retired';

CREATE FUNCTION lock_authority(p_epoch integer) RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
    UPDATE authority SET epoch = p_epoch WHERE epoch = p_epoch;
    RETURN FOUND;
END;
$$;

CREATE FUNCTION canonical_evidence(items jsonb) RETURNS jsonb LANGUAGE sql IMMUTABLE AS $$
    SELECT coalesce(jsonb_agg(DISTINCT item ORDER BY item), '[]'::jsonb)
    FROM jsonb_array_elements(items) AS item
    WHERE jsonb_typeof(item) = 'string' AND (item #>> '{}') !~ '^[[:space:]]|[[:space:]]$|^$';
$$;

CREATE FUNCTION plan(p_epoch integer, p_batch text, p_evidence jsonb, p_complete boolean)
RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE
    normalized jsonb;
    hold boolean;
BEGIN
    IF p_batch IS NULL OR p_batch ~ '^[[:space:]]|[[:space:]]$|^$' OR NOT lock_authority(p_epoch) THEN
        RETURN false;
    END IF;
    IF jsonb_typeof(p_evidence) IS DISTINCT FROM 'array' THEN
        p_evidence := '[]';
        p_complete := false;
    END IF;
    normalized := canonical_evidence(p_evidence);
    hold := p_complete IS NOT TRUE OR NOT (normalized @> p_evidence);
    INSERT INTO batches (batch, initial_evidence, evidence, held)
    VALUES (p_batch, normalized, normalized, hold)
    ON CONFLICT (batch) DO UPDATE
    SET held = batches.held OR excluded.held OR batches.initial_evidence <> excluded.evidence,
        evidence = canonical_evidence(batches.evidence || excluded.evidence)
    RETURNING held INTO hold;
    RETURN NOT hold;
END;
$$;

CREATE FUNCTION eligible(p_batch text, p_category text) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT FROM batches WHERE batch = p_batch
          AND CASE WHEN held THEN p_category = 'health' ELSE evidence ? p_category END
    );
$$;

CREATE FUNCTION claim(p_epoch integer, p_batch text, p_category text)
RETURNS uuid LANGUAGE plpgsql AS $$
DECLARE
    attempt uuid;
    alert boolean;
BEGIN
    IF NOT lock_authority(p_epoch) THEN
        RETURN NULL;
    END IF;
    IF p_category NOT IN ('release', 'third-party', 'health', 'inventory') OR NOT eligible(p_batch, p_category) THEN
        RETURN NULL;
    END IF;
    SELECT EXISTS (
        SELECT FROM attempts WHERE category = p_category AND provider = 'github' AND state = 'confirmed'
    ) INTO alert;
    INSERT INTO attempts (epoch, batch, category, provider)
    VALUES (p_epoch, p_batch, p_category, CASE WHEN alert THEN 'discord' ELSE 'github' END)
    ON CONFLICT DO NOTHING
    RETURNING id INTO attempt;
    RETURN attempt;
END;
$$;

CREATE FUNCTION dispatch(p_epoch integer, p_id uuid) RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
    IF NOT lock_authority(p_epoch) THEN
        RETURN false;
    END IF;
    UPDATE attempts SET state = 'dispatching'
    WHERE epoch = p_epoch AND id = p_id AND state = 'reserved' AND eligible(batch, category);
    RETURN FOUND;
END;
$$;

CREATE FUNCTION confirm(p_epoch integer, p_id uuid, p_provider text, p_destination text, p_receipt text)
RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
    IF NOT lock_authority(p_epoch) OR p_receipt IS NULL OR p_receipt ~ '^[[:space:]]|[[:space:]]$|^$' THEN
        RETURN false;
    END IF;
    UPDATE attempts SET state = 'confirmed', receipt = p_receipt
    WHERE epoch = p_epoch AND id = p_id AND provider = p_provider AND destination = p_destination
      AND (state = 'dispatching' OR (state = 'confirmed' AND receipt = p_receipt))
      AND NOT EXISTS (
          SELECT FROM attempts WHERE provider = p_provider AND destination = p_destination
            AND receipt = p_receipt AND id <> p_id
      );
    RETURN FOUND;
END;
$$;

CREATE FUNCTION retire(p_epoch integer, p_id uuid, absent boolean, fenced boolean)
RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
    IF NOT lock_authority(p_epoch) OR absent IS NOT TRUE OR fenced IS NOT TRUE THEN
        RETURN false;
    END IF;
    UPDATE attempts SET state = 'retired'
    WHERE epoch = p_epoch AND id = p_id AND state IN ('reserved', 'dispatching');
    RETURN FOUND;
END;
$$;
