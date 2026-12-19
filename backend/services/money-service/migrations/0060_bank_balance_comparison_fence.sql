SET LOCAL lock_timeout = '5s';
SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'));
LOCK TABLE bank_balance_comparison IN ACCESS EXCLUSIVE MODE;
LOCK TABLE bank_balance_observation IN ACCESS EXCLUSIVE MODE;

ALTER TABLE bank_balance_observation
    ADD COLUMN baseline_generation_id bigint REFERENCES bank_balance_generation,
    ADD COLUMN legacy_sums_quarantined boolean,
    ADD CONSTRAINT bank_balance_observation_is_of_one_day
        UNIQUE (observation_id, day, cut_off, mode),
    ADD CONSTRAINT bank_balance_observation_has_the_evidence_of_its_mode CHECK (
        mode IN ('LEGACY_WITH_SHADOW', 'CHECKPOINT', 'FULL_REFERENCE')
        AND (mode <> 'LEGACY_WITH_SHADOW' OR failure IS NOT NULL
             OR (tail IS NOT NULL AND reference IS NOT NULL AND observed_watermark IS NOT NULL))
        AND (mode <> 'CHECKPOINT'
             OR (failure IS NULL AND checkpoint_id IS NOT NULL AND observed_watermark IS NOT NULL
                 AND tail IS NOT NULL AND generation_id IS NOT NULL))
        AND (mode <> 'FULL_REFERENCE'
             OR (failure IS NULL AND reference IS NOT NULL AND observed_watermark IS NOT NULL
                 AND checkpoint_id IS NULL))
    ),
    ADD CONSTRAINT bank_balance_observation_failed_with_nothing_read CHECK (
        failure IS NULL
        OR (new_total IS NULL AND tail IS NULL AND reference IS NULL AND observed_watermark IS NULL
            AND checkpoint_id IS NULL AND baseline_generation_id IS NULL)
    ),
    ADD CONSTRAINT bank_balance_observation_baseline_is_its_generation CHECK (
        baseline_generation_id IS NULL
        OR (generation_id IS NOT NULL AND baseline_generation_id = generation_id
            AND failure IS NULL AND observed_watermark IS NOT NULL AND tail IS NOT NULL
            AND reference IS NOT NULL)
    ),
    ADD CONSTRAINT bank_balance_observation_sums_are_whole CHECK (
        array_position(compared, NULL) IS NULL AND array_position(new_total, NULL) IS NULL
        AND array_position(tail, NULL) IS NULL AND array_position(reference, NULL) IS NULL
    );

CREATE TABLE bank_balance_checkpoint_activation (
    the_only_row boolean PRIMARY KEY DEFAULT true CHECK (the_only_row),
    generation_id bigint NOT NULL REFERENCES bank_balance_generation,
    algorithm_version integer NOT NULL,
    head_checkpoint_id bigint NOT NULL REFERENCES bank_balance_checkpoint,
    state_revision bigint NOT NULL,
    observation_ids bigint[] NOT NULL,
    drills text NOT NULL,
    activated_by text NOT NULL,
    reason text NOT NULL,
    request_id uuid NOT NULL UNIQUE,
    activated_at timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE bank_balance_comparison
    ADD COLUMN completion_mode text,
    ADD COLUMN observation_id bigint;

ALTER TABLE bank_balance_comparison DISABLE TRIGGER bank_balance_comparison_is_kept;
UPDATE bank_balance_comparison SET completion_mode = 'BEFORE_THE_FENCE' WHERE compared_at IS NOT NULL;
ALTER TABLE bank_balance_comparison ENABLE TRIGGER bank_balance_comparison_is_kept;

ALTER TABLE bank_balance_comparison
    ADD CONSTRAINT bank_balance_comparison_completed_with_its_evidence CHECK (
        compared_at IS NULL
        OR (cut_off IS NOT NULL AND completion_mode IS NOT NULL
            AND ((completion_mode IN ('LEGACY_WITH_SHADOW', 'CHECKPOINT', 'FULL_REFERENCE')
                  AND observation_id IS NOT NULL)
                 OR (completion_mode = 'BEFORE_THE_FENCE' AND observation_id IS NULL)))
    ),
    ADD CONSTRAINT bank_balance_comparison_pending_without_completion CHECK (
        compared_at IS NOT NULL OR (completion_mode IS NULL AND observation_id IS NULL)
    ),
    ADD CONSTRAINT bank_balance_comparison_is_one_evidence_of_its_day UNIQUE (day, observation_id),
    ADD CONSTRAINT bank_balance_comparison_evidence_is_of_its_day
        FOREIGN KEY (observation_id, day, cut_off, completion_mode)
        REFERENCES bank_balance_observation (observation_id, day, cut_off, mode);

DO $$
BEGIN
    EXECUTE format(
        'ALTER TABLE bank_balance_comparison ADD CONSTRAINT bank_balance_comparison_before_the_fence_only_before_it '
        'CHECK (completion_mode IS DISTINCT FROM %L OR (comparison_id <= %s AND comparison_id <> ALL (%L::bigint[])))',
        'BEFORE_THE_FENCE',
        (SELECT coalesce(max(comparison_id), 0) FROM bank_balance_comparison WHERE compared_at IS NOT NULL),
        (SELECT coalesce(array_agg(comparison_id ORDER BY comparison_id), '{}') FROM bank_balance_comparison
          WHERE compared_at IS NULL)
    );
END;
$$;
