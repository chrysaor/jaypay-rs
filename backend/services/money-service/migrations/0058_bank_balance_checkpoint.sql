CREATE TABLE bank_balance_generation (
    generation_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    incarnation uuid NOT NULL,
    system_identifier text,
    timeline bigint,
    first_seen_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE bank_balance_checkpoint (
    checkpoint_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    root_checkpoint_id bigint REFERENCES bank_balance_checkpoint,
    built_on_checkpoint_id bigint UNIQUE REFERENCES bank_balance_checkpoint,
    origin text NOT NULL,
    watermark xid8 NOT NULL,
    cut_off timestamptz NOT NULL,
    generation_id bigint NOT NULL REFERENCES bank_balance_generation,
    algorithm_version integer NOT NULL,
    summed bigint[] NOT NULL CHECK (cardinality(summed) = 7),
    closed_since bigint[] CHECK (cardinality(closed_since) = 7),
    dated_since bigint[] CHECK (cardinality(dated_since) = 7),
    read_at timestamptz NOT NULL,
    written_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((origin = 'INCREMENT') = (built_on_checkpoint_id IS NOT NULL)),
    CHECK ((origin = 'INCREMENT') = (root_checkpoint_id IS NOT NULL)),
    CHECK ((origin = 'INCREMENT') = (closed_since IS NOT NULL AND dated_since IS NOT NULL))
);

CREATE TABLE bank_balance_checkpoint_state (
    the_only_row boolean PRIMARY KEY DEFAULT true CHECK (the_only_row),
    head_checkpoint_id bigint REFERENCES bank_balance_checkpoint,
    generation_id bigint REFERENCES bank_balance_generation,
    algorithm_version integer NOT NULL,
    eligibility text NOT NULL,
    quarantined_from_checkpoint_id bigint REFERENCES bank_balance_checkpoint,
    revision bigint NOT NULL CHECK (revision >= 0),
    changed_at timestamptz NOT NULL DEFAULT now(),
    observed_since timestamptz NOT NULL DEFAULT now()
);

INSERT INTO bank_balance_checkpoint_state (algorithm_version, eligibility, revision)
VALUES (1, 'UNVERIFIED', 0);

CREATE TABLE bank_balance_observation (
    observation_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    day date NOT NULL,
    mode text NOT NULL,
    chain text,
    checkpoint_id bigint REFERENCES bank_balance_checkpoint,
    observed_watermark xid8,
    cut_off timestamptz NOT NULL,
    generation_id bigint REFERENCES bank_balance_generation,
    algorithm_version integer NOT NULL,
    compared bigint[] NOT NULL CHECK (cardinality(compared) = 5),
    new_total bigint[] CHECK (cardinality(new_total) = 7),
    tail bigint[] CHECK (cardinality(tail) = 7),
    reference bigint[] CHECK (cardinality(reference) = 7),
    payouts_not_confirmed bigint NOT NULL,
    remittances_not_sent bigint NOT NULL,
    remittances_not_confirmed bigint NOT NULL,
    top_ups_not_credited bigint NOT NULL,
    evidence text NOT NULL,
    failure text,
    observed_at timestamptz NOT NULL,
    CHECK ((evidence = 'NOT_COMPARABLE') OR (new_total IS NOT NULL AND reference IS NOT NULL
        AND tail IS NOT NULL AND observed_watermark IS NOT NULL)),
    CHECK ((failure IS NULL) OR (evidence = 'NOT_COMPARABLE' AND chain IS NULL))
);

CREATE INDEX bank_balance_observation_day ON bank_balance_observation (day, observation_id);
