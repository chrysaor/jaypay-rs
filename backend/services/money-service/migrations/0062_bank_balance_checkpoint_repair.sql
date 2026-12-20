SET LOCAL lock_timeout = '5s';
CREATE TEMPORARY TABLE bank_balance_lines_unseen_before_0062 ON COMMIT DROP AS
SELECT line.line_id FROM ledger_line line
JOIN ledger_entry entry ON entry.entry_key = line.entry_key
WHERE line.posting_xid IS DISTINCT FROM entry.posting_xid
  AND NOT EXISTS (SELECT 1 FROM bank_balance_integrity_finding found
    WHERE found.line_id = line.line_id);

SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'));
LOCK TABLE bank_balance_checkpoint_state IN ACCESS EXCLUSIVE MODE;
LOCK TABLE bank_balance_observation IN ACCESS EXCLUSIVE MODE;
LOCK TABLE bank_balance_comparison_revision IN ACCESS EXCLUSIVE MODE;
LOCK TABLE bank_balance_revision_work IN ACCESS EXCLUSIVE MODE;
LOCK TABLE bank_balance_coverage_obligation IN ACCESS EXCLUSIVE MODE;
LOCK TABLE bank_balance_integrity_finding IN ACCESS EXCLUSIVE MODE;
LOCK TABLE bank_balance_checkpoint IN ACCESS EXCLUSIVE MODE;

ALTER TABLE bank_balance_generation ADD COLUMN retired_at timestamptz;

UPDATE bank_balance_generation generation SET retired_at = obligation.created_at
FROM (SELECT generation_id, min(created_at) AS created_at FROM bank_balance_coverage_obligation
      WHERE reason = 'ABANDONED_HISTORY' GROUP BY generation_id) obligation
WHERE obligation.generation_id = generation.generation_id;

ALTER TABLE bank_balance_checkpoint
    ADD CONSTRAINT bank_balance_checkpoint_sums_are_flat_lists_from_one CHECK (
        array_ndims(summed) = 1 AND array_lower(summed, 1) = 1
        AND (closed_since IS NULL OR (array_ndims(closed_since) = 1 AND array_lower(closed_since, 1) = 1))
        AND (dated_since IS NULL OR (array_ndims(dated_since) = 1 AND array_lower(dated_since, 1) = 1))
    );

CREATE TABLE bank_balance_checkpoint_request (
    request_id uuid PRIMARY KEY,
    staff text NOT NULL,
    action text NOT NULL
        CONSTRAINT bank_balance_checkpoint_request_action_is_named CHECK (action IN (
            'APPROVE_CANDIDATE', 'RECORD_FINDING_EVENTS', 'DISPOSE_READS', 'RESTART_HISTORY',
            'END_OBLIGATION')),
    target text NOT NULL,
    state_revision bigint NOT NULL,
    reason text NOT NULL,
    digest_version smallint NOT NULL
        CONSTRAINT bank_balance_checkpoint_request_digest_has_a_version CHECK (digest_version > 0),
    body_digest text NOT NULL,
    answer jsonb NOT NULL,
    asked_at timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE bank_balance_checkpoint_state
    ADD COLUMN history_stopped text,
    ADD COLUMN head_standing text,
    ADD COLUMN verification_owed_for_checkpoint_id bigint REFERENCES bank_balance_checkpoint,
    ADD COLUMN verification_owed_since timestamptz,
    ADD COLUMN lines_unseen bigint;

ALTER TABLE bank_balance_checkpoint_verification
    ADD COLUMN lines_unseen bigint
        CONSTRAINT bank_balance_checkpoint_verification_lines_unseen_are_counted
        CHECK (lines_unseen >= 0),
    ADD CONSTRAINT bank_balance_checkpoint_verification_counts_unseen_lines_of_its_scan
        CHECK (lines_unseen IS NULL OR lines_not_of_their_entry IS NOT NULL);

UPDATE bank_balance_checkpoint_state state SET
    history_stopped = CASE WHEN state.eligibility IN ('WATERMARK_REGRESSED', 'GENERATION_UNKNOWN')
        THEN state.eligibility END,
    head_standing = CASE
        WHEN state.eligibility IN ('VERIFIED', 'UNVERIFIED', 'VERIFICATION_FAILED') THEN state.eligibility
        ELSE coalesce((SELECT verified.state FROM bank_balance_checkpoint_verification verified
            WHERE verified.checkpoint_id = state.head_checkpoint_id
              AND verified.eligibility_after IS NOT NULL
              AND verified.state IN ('VERIFIED', 'VERIFICATION_FAILED')
            ORDER BY verified.verification_id DESC LIMIT 1), 'UNVERIFIED') END,
    lines_unseen = (SELECT count(*) FROM bank_balance_lines_unseen_before_0062 unseen
        WHERE NOT EXISTS (SELECT 1 FROM bank_balance_integrity_finding found
            WHERE found.line_id = unseen.line_id));

UPDATE bank_balance_checkpoint_state state SET
    eligibility = derived.eligibility,
    revision = state.revision + 1,
    changed_at = now()
FROM (SELECT CASE
        WHEN history_stopped IS NOT NULL THEN history_stopped
        WHEN lines_unseen <> 0 OR EXISTS (SELECT 1 FROM bank_balance_integrity_finding)
            THEN 'INTEGRITY_FINDING'
        WHEN quarantined_from_checkpoint_id IS NOT NULL THEN 'SUM_MISMATCH'
        ELSE head_standing END AS eligibility
      FROM bank_balance_checkpoint_state) derived
WHERE derived.eligibility IS DISTINCT FROM state.eligibility;

ALTER TABLE bank_balance_checkpoint_state
    ALTER COLUMN head_standing SET NOT NULL,
    ALTER COLUMN lines_unseen SET NOT NULL,
    ADD CONSTRAINT bank_balance_checkpoint_state_facts_are_named CHECK (
        (history_stopped IS NULL OR history_stopped IN ('WATERMARK_REGRESSED', 'GENERATION_UNKNOWN'))
        AND head_standing IN ('VERIFIED', 'UNVERIFIED', 'VERIFICATION_FAILED')
        AND lines_unseen >= 0
    ),
    ADD CONSTRAINT bank_balance_checkpoint_state_eligibility_follows_its_facts CHECK (
        (history_stopped IS NOT NULL AND eligibility = history_stopped)
        OR (history_stopped IS NULL AND (
            eligibility = 'INTEGRITY_FINDING'
            OR (quarantined_from_checkpoint_id IS NOT NULL AND lines_unseen = 0
                AND eligibility IN ('SUM_MISMATCH', 'REBUILD_PENDING'))
            OR (quarantined_from_checkpoint_id IS NULL AND lines_unseen = 0
                AND eligibility = head_standing)))
    ),
    ADD CONSTRAINT bank_balance_checkpoint_state_owes_a_verification_of_its_head CHECK ((
        verification_owed_for_checkpoint_id IS NULL
        OR (verification_owed_for_checkpoint_id = head_checkpoint_id
            AND head_standing <> 'VERIFIED')
    ) IS TRUE),
    ADD CONSTRAINT bank_balance_checkpoint_state_owes_a_verification_since_it_was_asked CHECK (
        (verification_owed_for_checkpoint_id IS NULL) = (verification_owed_since IS NULL)
    );

CREATE TABLE bank_balance_checkpoint_repair (
    repair_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    generation_id bigint NOT NULL REFERENCES bank_balance_generation,
    algorithm_version integer NOT NULL,
    head_checkpoint_id bigint NOT NULL REFERENCES bank_balance_checkpoint,
    watermark xid8 NOT NULL,
    cut_off timestamptz NOT NULL,
    quarantined_from_checkpoint_id bigint NOT NULL REFERENCES bank_balance_checkpoint,
    bound_at_revision bigint NOT NULL,
    cursor_checkpoint_id bigint REFERENCES bank_balance_checkpoint,
    validated bigint[]
        CONSTRAINT bank_balance_checkpoint_repair_validated_is_whole
        CHECK (cardinality(validated) = 7 AND array_position(validated, NULL) IS NULL),
    validated_watermark xid8,
    validated_cut_off timestamptz,
    earliest_invalid_checkpoint_id bigint REFERENCES bank_balance_checkpoint,
    scope text
        CONSTRAINT bank_balance_checkpoint_repair_scope_is_named
        CHECK (scope IN ('FROM_STEP', 'ROOT')),
    scope_reason text,
    state text NOT NULL
        CONSTRAINT bank_balance_checkpoint_repair_state_is_named CHECK (state IN (
            'LOCATING', 'READING', 'CONFIRMED', 'READS_DIFFER', 'SUPERSEDED', 'APPROVED')),
    superseded_why text,
    disposition text,
    disposed_by_request_id uuid UNIQUE REFERENCES bank_balance_checkpoint_request,
    last_failure text
        CONSTRAINT bank_balance_checkpoint_repair_failure_is_named CHECK (last_failure IN (
            'TIMED_OUT', 'LOCK_NOT_AVAILABLE', 'SERIALIZATION_FAILED', 'UNREADABLE', 'DATABASE_FAILED')),
    started_at timestamptz NOT NULL DEFAULT now(),
    changed_at timestamptz NOT NULL DEFAULT now(),
    progressed_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    CONSTRAINT bank_balance_checkpoint_repair_cursor_has_its_prefix
        CHECK ((cursor_checkpoint_id IS NULL) = (validated IS NULL)
            AND (validated IS NULL) = (validated_watermark IS NULL)
            AND (validated IS NULL) = (validated_cut_off IS NULL)),
    CONSTRAINT bank_balance_checkpoint_repair_scope_has_its_step CHECK (
        (scope IS NULL AND scope_reason IS NULL)
        OR (scope = 'FROM_STEP' AND earliest_invalid_checkpoint_id IS NOT NULL)
        OR (scope = 'ROOT' AND scope_reason IS NOT NULL)
    ),
    CONSTRAINT bank_balance_checkpoint_repair_located_before_its_reads
        CHECK (state IN ('LOCATING', 'SUPERSEDED') OR scope IS NOT NULL),
    CONSTRAINT bank_balance_checkpoint_repair_ends_by_its_state CHECK (
        (state IN ('LOCATING', 'READING', 'CONFIRMED') AND ended_at IS NULL
            AND disposed_by_request_id IS NULL)
        OR (state = 'READS_DIFFER' AND (ended_at IS NULL) = (disposed_by_request_id IS NULL)
            AND (disposition IS NULL) = (disposed_by_request_id IS NULL))
        OR (state = 'SUPERSEDED' AND ended_at IS NOT NULL AND superseded_why IS NOT NULL)
        OR (state = 'APPROVED' AND ended_at IS NOT NULL)
    )
);

CREATE UNIQUE INDEX bank_balance_checkpoint_repair_one_open
    ON bank_balance_checkpoint_repair ((true)) WHERE ended_at IS NULL;

CREATE TABLE bank_balance_checkpoint_repair_read (
    read_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    repair_id bigint NOT NULL REFERENCES bank_balance_checkpoint_repair,
    ordinal integer NOT NULL
        CONSTRAINT bank_balance_checkpoint_repair_read_ordinal_counts_from_one CHECK (ordinal >= 1),
    watermark xid8 NOT NULL,
    cut_off timestamptz NOT NULL,
    vector bigint[]
        CONSTRAINT bank_balance_checkpoint_repair_read_vector_is_whole
        CHECK (cardinality(vector) = 7 AND array_position(vector, NULL) IS NULL),
    snapshot_xmin xid8,
    lines_not_of_their_entry bigint,
    lines_unseen bigint,
    findings_unsettled bigint,
    scan_finished boolean NOT NULL,
    complete boolean NOT NULL,
    failure text
        CONSTRAINT bank_balance_checkpoint_repair_read_failure_is_named CHECK (failure IN (
            'TIMED_OUT', 'LOCK_NOT_AVAILABLE', 'SERIALIZATION_FAILED', 'UNREADABLE', 'DATABASE_FAILED')),
    read_at timestamptz NOT NULL,
    CONSTRAINT bank_balance_checkpoint_repair_read_is_numbered_once UNIQUE (repair_id, ordinal),
    CONSTRAINT bank_balance_checkpoint_repair_read_of_its_repair UNIQUE (read_id, repair_id),
    CONSTRAINT bank_balance_checkpoint_repair_read_failed_with_its_reason CHECK (
        failure IS NOT NULL OR (vector IS NOT NULL AND snapshot_xmin IS NOT NULL AND scan_finished)
    ),
    CONSTRAINT bank_balance_checkpoint_repair_read_failed_in_the_read_or_the_scan CHECK (
        failure IS NULL OR vector IS NULL OR NOT scan_finished
    ),
    CONSTRAINT bank_balance_checkpoint_repair_read_scan_has_its_numbers CHECK (
        NOT scan_finished
        OR (lines_not_of_their_entry IS NOT NULL AND lines_unseen IS NOT NULL
            AND findings_unsettled IS NOT NULL)
    ),
    CONSTRAINT bank_balance_checkpoint_repair_read_complete_by_its_evidence CHECK (
        complete = coalesce(failure IS NULL AND scan_finished AND lines_unseen = 0
            AND findings_unsettled = 0 AND snapshot_xmin >= watermark, false)
    )
);

CREATE TABLE bank_balance_checkpoint_candidate (
    candidate_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    repair_id bigint NOT NULL UNIQUE REFERENCES bank_balance_checkpoint_repair,
    first_read_id bigint NOT NULL,
    second_read_id bigint NOT NULL,
    vector bigint[] NOT NULL
        CONSTRAINT bank_balance_checkpoint_candidate_vector_is_whole
        CHECK (cardinality(vector) = 7 AND array_position(vector, NULL) IS NULL),
    pending_revision bigint NOT NULL,
    confirmed_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT bank_balance_checkpoint_candidate_reads_in_order CHECK (first_read_id < second_read_id),
    CONSTRAINT bank_balance_checkpoint_candidate_first_read_of_its_repair
        FOREIGN KEY (first_read_id, repair_id)
        REFERENCES bank_balance_checkpoint_repair_read (read_id, repair_id),
    CONSTRAINT bank_balance_checkpoint_candidate_second_read_of_its_repair
        FOREIGN KEY (second_read_id, repair_id)
        REFERENCES bank_balance_checkpoint_repair_read (read_id, repair_id)
);

CREATE TABLE bank_balance_checkpoint_replacement (
    replacement_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    candidate_id bigint NOT NULL UNIQUE REFERENCES bank_balance_checkpoint_candidate,
    request_id uuid NOT NULL UNIQUE REFERENCES bank_balance_checkpoint_request,
    replaced_checkpoint_id bigint NOT NULL REFERENCES bank_balance_checkpoint,
    root_checkpoint_id bigint NOT NULL UNIQUE REFERENCES bank_balance_checkpoint,
    kept bigint[] NOT NULL,
    rebuilt bigint[] NOT NULL,
    earliest_invalid_checkpoint_id bigint REFERENCES bank_balance_checkpoint,
    scope text NOT NULL
        CONSTRAINT bank_balance_checkpoint_replacement_scope_is_named
        CHECK (scope IN ('FROM_STEP', 'ROOT')),
    staff text NOT NULL,
    reason text NOT NULL,
    replaced_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT bank_balance_checkpoint_replacement_keeps_seven_sums_and_rebuilds_them_whole CHECK (
        cardinality(kept) = 7
        AND cardinality(rebuilt) = 7 AND array_position(rebuilt, NULL) IS NULL
    )
);

ALTER TABLE bank_balance_coverage_obligation
    ADD COLUMN ended_by_request_id uuid UNIQUE REFERENCES bank_balance_checkpoint_request,
    ADD CONSTRAINT bank_balance_coverage_obligation_ended_by_a_request_has_ended
        CHECK (ended_by_request_id IS NULL OR ended_at IS NOT NULL);

CREATE TABLE bank_balance_checkpoint_restart (
    restart_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    request_id uuid NOT NULL UNIQUE REFERENCES bank_balance_checkpoint_request,
    stopped text NOT NULL
        CONSTRAINT bank_balance_checkpoint_restart_stop_is_named
        CHECK (stopped IN ('WATERMARK_REGRESSED', 'GENERATION_UNKNOWN')),
    head_checkpoint_id bigint REFERENCES bank_balance_checkpoint,
    generation_id bigint REFERENCES bank_balance_generation,
    obligation_id bigint UNIQUE REFERENCES bank_balance_coverage_obligation,
    staff text NOT NULL,
    reason text NOT NULL,
    restarted_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE bank_balance_integrity_event_batch (
    batch_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    request_id uuid NOT NULL UNIQUE REFERENCES bank_balance_checkpoint_request,
    event text NOT NULL
        CONSTRAINT bank_balance_integrity_event_batch_event_is_named
        CHECK (event IN ('REPORTED', 'ACCEPTED_AS_POSTED')),
    closes boolean GENERATED ALWAYS AS (event = 'ACCEPTED_AS_POSTED') STORED,
    tracked_at text,
    explanation text,
    staff text NOT NULL,
    reason text NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT bank_balance_integrity_event_batch_closes_once UNIQUE (batch_id, closes),
    CONSTRAINT bank_balance_integrity_event_batch_has_what_its_event_needs CHECK (
        (event <> 'REPORTED' OR tracked_at IS NOT NULL)
        AND (event <> 'ACCEPTED_AS_POSTED' OR explanation IS NOT NULL)
    )
);

CREATE TABLE bank_balance_integrity_event (
    batch_id bigint NOT NULL,
    finding_id bigint NOT NULL REFERENCES bank_balance_integrity_finding,
    closes boolean NOT NULL,
    PRIMARY KEY (finding_id, batch_id),
    CONSTRAINT bank_balance_integrity_event_is_of_its_batch
        FOREIGN KEY (batch_id, closes) REFERENCES bank_balance_integrity_event_batch (batch_id, closes)
);

CREATE UNIQUE INDEX bank_balance_integrity_finding_closed_once
    ON bank_balance_integrity_event (finding_id) WHERE closes;

CREATE TABLE bank_balance_recount_work (
    work_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    replacement_id bigint UNIQUE REFERENCES bank_balance_checkpoint_replacement,
    event_batch_id bigint UNIQUE REFERENCES bank_balance_integrity_event_batch,
    reason text NOT NULL
        CONSTRAINT bank_balance_recount_work_reason_is_named
        CHECK (reason IN ('CHECKPOINT_REPLACED', 'FINDING_ACCEPTED')),
    generation_id bigint NOT NULL REFERENCES bank_balance_generation,
    algorithm_version integer NOT NULL,
    first_day date NOT NULL,
    last_day date NOT NULL,
    next_day date NOT NULL,
    days_inspected integer NOT NULL DEFAULT 0
        CONSTRAINT bank_balance_recount_work_inspected_are_counted CHECK (days_inspected >= 0),
    days_revised integer NOT NULL DEFAULT 0,
    detected_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    ended_as text
        CONSTRAINT bank_balance_recount_work_end_is_named CHECK (ended_as IN ('COVERED', 'ABANDONED')),
    ended_by_obligation_id bigint REFERENCES bank_balance_coverage_obligation,
    CONSTRAINT bank_balance_recount_work_has_one_cause CHECK (
        (reason = 'CHECKPOINT_REPLACED' AND replacement_id IS NOT NULL AND event_batch_id IS NULL)
        OR (reason = 'FINDING_ACCEPTED' AND event_batch_id IS NOT NULL AND replacement_id IS NULL)
    ),
    CONSTRAINT bank_balance_recount_work_revised_are_inspected
        CHECK (days_revised >= 0 AND days_revised <= days_inspected),
    CONSTRAINT bank_balance_recount_work_range_is_in_order
        CHECK (first_day <= next_day AND next_day <= last_day + 1),
    CONSTRAINT bank_balance_recount_work_ends_by_its_range CHECK ((
        (ended_at IS NULL AND ended_as IS NULL AND ended_by_obligation_id IS NULL
            AND next_day <= last_day)
        OR (ended_at IS NOT NULL AND ended_as = 'COVERED' AND ended_by_obligation_id IS NULL
            AND next_day = last_day + 1)
        OR (ended_at IS NOT NULL AND ended_as = 'ABANDONED' AND ended_by_obligation_id IS NOT NULL)
    ) IS TRUE)
);

CREATE INDEX bank_balance_recount_work_open
    ON bank_balance_recount_work (work_id) WHERE ended_at IS NULL;

ALTER TABLE bank_balance_revision_work
    DROP CONSTRAINT bank_balance_revision_work_ends_at_the_end_of_its_range,
    ADD COLUMN ended_as text
        CONSTRAINT bank_balance_revision_work_end_is_named CHECK (ended_as IN ('COVERED', 'ABANDONED')),
    ADD COLUMN ended_by_obligation_id bigint REFERENCES bank_balance_coverage_obligation;

UPDATE bank_balance_revision_work SET ended_as = 'COVERED' WHERE ended_at IS NOT NULL;

ALTER TABLE bank_balance_revision_work
    ADD CONSTRAINT bank_balance_revision_work_ends_by_its_range CHECK ((
        (ended_at IS NULL AND ended_as IS NULL AND ended_by_obligation_id IS NULL
            AND next_day <= last_day)
        OR (ended_at IS NOT NULL AND ended_as = 'COVERED' AND ended_by_obligation_id IS NULL
            AND next_day = last_day + 1)
        OR (ended_at IS NOT NULL AND ended_as = 'ABANDONED' AND ended_by_obligation_id IS NOT NULL)
    ) IS TRUE);

ALTER TABLE bank_balance_observation
    DROP CONSTRAINT bank_balance_observation_baseline_is_its_generation,
    ADD CONSTRAINT bank_balance_observation_baseline_has_the_basis_of_its_mode CHECK (
        baseline_generation_id IS NULL
        OR (generation_id IS NOT NULL AND baseline_generation_id = generation_id
            AND failure IS NULL AND observed_watermark IS NOT NULL AND tail IS NOT NULL
            AND ((mode = 'CHECKPOINT' AND new_total IS NOT NULL)
                 OR (mode <> 'CHECKPOINT' AND reference IS NOT NULL)))
    );

ALTER TABLE bank_balance_comparison_revision
    RENAME COLUMN changed_from_the_original_reference TO changed_from_the_original;

ALTER TABLE bank_balance_comparison_revision
    ADD COLUMN original_basis text NOT NULL DEFAULT 'REFERENCE',
    ADD COLUMN recount_work_id bigint REFERENCES bank_balance_recount_work,
    ALTER COLUMN work_id DROP NOT NULL;

ALTER TABLE bank_balance_comparison_revision
    ALTER COLUMN original_basis DROP DEFAULT,
    ADD CONSTRAINT bank_balance_comparison_revision_original_basis_is_named
        CHECK (original_basis IN ('REFERENCE', 'PUBLISHED')),
    ADD CONSTRAINT bank_balance_comparison_revision_has_one_work CHECK (
        (reason = 'LATE_ENTRY' AND work_id IS NOT NULL AND recount_work_id IS NULL)
        OR (reason IN ('CHECKPOINT_REPLACED', 'FINDING_ACCEPTED') AND recount_work_id IS NOT NULL
            AND work_id IS NULL)
    );

CREATE TABLE bank_balance_accepted_basis (
    basis_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    day date NOT NULL,
    number integer NOT NULL
        CONSTRAINT bank_balance_accepted_basis_counts_from_one CHECK (number >= 1),
    original_observation_id bigint NOT NULL,
    total bigint[] NOT NULL,
    tail bigint[] NOT NULL,
    cut_off timestamptz NOT NULL,
    watermark xid8 NOT NULL,
    generation_id bigint NOT NULL REFERENCES bank_balance_generation,
    algorithm_version integer NOT NULL,
    source text NOT NULL
        CONSTRAINT bank_balance_accepted_basis_source_is_named
        CHECK (source IN ('ORIGINAL', 'LATE_ENTRY', 'RECOUNT')),
    original_basis text NOT NULL
        CONSTRAINT bank_balance_accepted_basis_original_basis_is_named
        CHECK (original_basis IN ('REFERENCE', 'PUBLISHED')),
    read_xmin xid8 NOT NULL,
    revision_id bigint UNIQUE REFERENCES bank_balance_comparison_revision,
    recount_work_id bigint REFERENCES bank_balance_recount_work,
    accepted_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT bank_balance_accepted_basis_is_numbered_once_a_day UNIQUE (day, number),
    CONSTRAINT bank_balance_accepted_basis_is_of_the_original_of_its_day
        FOREIGN KEY (day, original_observation_id)
        REFERENCES bank_balance_comparison (day, observation_id),
    CONSTRAINT bank_balance_accepted_basis_vectors_are_whole CHECK (
        cardinality(total) = 7 AND array_position(total, NULL) IS NULL
        AND cardinality(tail) = 7 AND array_position(tail, NULL) IS NULL
    ),
    CONSTRAINT bank_balance_accepted_basis_has_the_shape_of_its_source CHECK (
        (source = 'ORIGINAL' AND number = 1 AND revision_id IS NULL AND recount_work_id IS NULL)
        OR (source = 'LATE_ENTRY' AND number > 1 AND revision_id IS NOT NULL
            AND recount_work_id IS NULL)
        OR (source = 'RECOUNT' AND number > 1 AND recount_work_id IS NOT NULL)
    )
);

INSERT INTO bank_balance_accepted_basis (day, number, original_observation_id, total, tail, cut_off,
    watermark, generation_id, algorithm_version, source, original_basis, read_xmin)
SELECT comparison.day, 1, original.observation_id,
    CASE WHEN original.mode = 'CHECKPOINT' THEN original.new_total ELSE original.reference END,
    original.tail, original.cut_off, original.observed_watermark, original.baseline_generation_id,
    original.algorithm_version, 'ORIGINAL',
    CASE WHEN original.mode = 'CHECKPOINT' THEN 'PUBLISHED' ELSE 'REFERENCE' END,
    original.observed_watermark
FROM bank_balance_comparison comparison
JOIN bank_balance_observation original ON original.observation_id = comparison.observation_id
WHERE comparison.compared_at IS NOT NULL AND original.baseline_generation_id IS NOT NULL
ORDER BY comparison.day;

INSERT INTO bank_balance_accepted_basis (day, number, original_observation_id, total, tail, cut_off,
    watermark, generation_id, algorithm_version, source, original_basis, read_xmin, revision_id)
SELECT revision.day, revision.number + 1, revision.original_observation_id, revision.total,
    revision.tail, original.cut_off, original.watermark, original.generation_id,
    original.algorithm_version, 'LATE_ENTRY', original.original_basis, revision.read_xmin,
    revision.revision_id
FROM bank_balance_comparison_revision revision
JOIN bank_balance_accepted_basis original ON original.day = revision.day AND original.number = 1
ORDER BY revision.revision_id;
