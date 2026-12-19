CREATE TABLE bank_balance_late_entry_check (
    check_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    observation_id bigint NOT NULL UNIQUE REFERENCES bank_balance_observation,
    base_observation_id bigint REFERENCES bank_balance_observation,
    next_base_observation_id bigint NOT NULL REFERENCES bank_balance_observation,
    generation_id bigint NOT NULL REFERENCES bank_balance_generation,
    algorithm_version integer NOT NULL,
    result text NOT NULL,
    tail_seen bigint[]
        CONSTRAINT bank_balance_late_entry_check_tail_is_whole
        CHECK (cardinality(tail_seen) = 7 AND array_position(tail_seen, NULL) IS NULL),
    earliest_recorded_at timestamptz,
    read_xmin xid8 NOT NULL,
    read_at timestamptz NOT NULL,
    CONSTRAINT bank_balance_late_entry_check_is_against_another_original
        CHECK (base_observation_id IS DISTINCT FROM observation_id),
    CONSTRAINT bank_balance_late_entry_check_has_the_shape_of_its_result CHECK (
        (result = 'FIRST' AND base_observation_id IS NULL AND tail_seen IS NULL
            AND earliest_recorded_at IS NULL)
        OR (result = 'NO_CHANGE' AND base_observation_id IS NOT NULL AND tail_seen IS NOT NULL)
        OR (result = 'LATE_ENTRY' AND base_observation_id IS NOT NULL AND tail_seen IS NOT NULL
            AND earliest_recorded_at IS NOT NULL)
    )
);

CREATE INDEX bank_balance_late_entry_check_of_a_base
    ON bank_balance_late_entry_check (base_observation_id, check_id);

CREATE TABLE bank_balance_coverage_obligation (
    obligation_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    generation_id bigint NOT NULL REFERENCES bank_balance_generation,
    algorithm_version integer NOT NULL,
    reason text NOT NULL,
    last_check_id bigint REFERENCES bank_balance_late_entry_check,
    base_observation_id bigint REFERENCES bank_balance_observation,
    first_day date,
    last_day date,
    next_day date,
    created_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    CONSTRAINT bank_balance_coverage_obligation_range_is_in_order
        CHECK (first_day IS NULL OR (first_day <= next_day AND next_day <= last_day + 1))
);

CREATE TABLE bank_balance_revision_work (
    work_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    check_id bigint NOT NULL UNIQUE REFERENCES bank_balance_late_entry_check,
    generation_id bigint NOT NULL REFERENCES bank_balance_generation,
    algorithm_version integer NOT NULL,
    reason text NOT NULL,
    first_day date NOT NULL,
    last_day date NOT NULL,
    next_day date NOT NULL,
    days_inspected integer NOT NULL DEFAULT 0 CHECK (days_inspected >= 0),
    days_revised integer NOT NULL DEFAULT 0
        CHECK (days_revised >= 0 AND days_revised <= days_inspected),
    detected_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    CONSTRAINT bank_balance_revision_work_range_is_in_order
        CHECK (first_day <= next_day AND next_day <= last_day + 1),
    CONSTRAINT bank_balance_revision_work_ends_at_the_end_of_its_range
        CHECK ((ended_at IS NOT NULL) = (next_day = last_day + 1))
);

CREATE INDEX bank_balance_revision_work_open
    ON bank_balance_revision_work (work_id) WHERE ended_at IS NULL;

CREATE TABLE bank_balance_comparison_revision (
    revision_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    day date NOT NULL,
    number integer NOT NULL CHECK (number >= 1),
    original_observation_id bigint NOT NULL,
    work_id bigint NOT NULL REFERENCES bank_balance_revision_work,
    reason text NOT NULL,
    tail bigint[] NOT NULL,
    total bigint[] NOT NULL,
    changed_from_the_original_reference bigint[] NOT NULL,
    changed_from_the_last_accepted bigint[] NOT NULL,
    read_xmin xid8 NOT NULL,
    observed_at timestamptz NOT NULL,
    CONSTRAINT bank_balance_comparison_revision_vectors_are_whole CHECK (
        cardinality(tail) = 7 AND array_position(tail, NULL) IS NULL
        AND cardinality(total) = 7 AND array_position(total, NULL) IS NULL
        AND cardinality(changed_from_the_original_reference) = 7
        AND array_position(changed_from_the_original_reference, NULL) IS NULL
        AND cardinality(changed_from_the_last_accepted) = 7
        AND array_position(changed_from_the_last_accepted, NULL) IS NULL
    ),
    CONSTRAINT bank_balance_comparison_revision_is_numbered_once_a_day UNIQUE (day, number),
    CONSTRAINT bank_balance_comparison_revision_is_of_the_original_of_its_day
        FOREIGN KEY (day, original_observation_id)
        REFERENCES bank_balance_comparison (day, observation_id)
);
