SET LOCAL lock_timeout = '5s';

CREATE TABLE scheduled_job (
    job_name text PRIMARY KEY CHECK (length(job_name) BETWEEN 1 AND 100),
    paused_until timestamptz,
    paused_by_change bigint,
    run_asked_by_change bigint,
    CONSTRAINT scheduled_job_paused_whole CHECK ((paused_until IS NULL) = (paused_by_change IS NULL))
);

CREATE TABLE scheduled_job_change (
    change_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    job_name text NOT NULL REFERENCES scheduled_job,
    action text NOT NULL CHECK (action IN ('PAUSE', 'RESUME', 'RUN_NOW')),
    request_key text NOT NULL CHECK (length(request_key) BETWEEN 1 AND 100),
    staff text NOT NULL CHECK (length(staff) BETWEEN 1 AND 200),
    reason_code text NOT NULL CHECK (length(reason_code) BETWEEN 1 AND 64),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 1000),
    reference text CHECK (length(reference) BETWEEN 1 AND 200),
    paused_until timestamptz,
    withdrew_change bigint REFERENCES scheduled_job_change,
    changed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT scheduled_job_change_asked_once UNIQUE (job_name, request_key),
    CONSTRAINT scheduled_job_change_pause_has_its_end CHECK ((action = 'PAUSE') = (paused_until IS NOT NULL)),
    CONSTRAINT scheduled_job_change_only_a_pause_withdraws CHECK (withdrew_change IS NULL OR action = 'PAUSE')
);

ALTER TABLE scheduled_job
    ADD CONSTRAINT scheduled_job_paused_by_a_change FOREIGN KEY (paused_by_change) REFERENCES scheduled_job_change,
    ADD CONSTRAINT scheduled_job_run_asked_by_a_change FOREIGN KEY (run_asked_by_change) REFERENCES scheduled_job_change;

INSERT INTO scheduled_job (job_name) VALUES ('check-remittances-against-the-ledger');

CREATE TABLE remittance_ledger_place (
    only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    walk_from text CHECK (walk_from ~ '^[0-9]{1,20}$'),
    ledger_incarnation text CHECK (length(ledger_incarnation) BETWEEN 1 AND 100),
    moved_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT remittance_ledger_place_names_the_ledger_of_its_place CHECK (
        walk_from IS NOT NULL OR ledger_incarnation IS NULL
    )
);

INSERT INTO remittance_ledger_place DEFAULT VALUES;

CREATE TABLE remittance_ledger_pass (
    pass_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    started_at timestamptz NOT NULL DEFAULT now(),
    started_by text NOT NULL DEFAULT 'TIMER' CHECK (started_by IN ('TIMER', 'STAFF')),
    asked_by_change bigint REFERENCES scheduled_job_change,
    stop_asked_by_change bigint REFERENCES scheduled_job_change,
    phase text NOT NULL DEFAULT 'WALKING'
        CHECK (phase IN ('WALKING', 'COMPARING', 'LOOKING_AGAIN', 'ENDED')),
    entries_from text CHECK (entries_from ~ '^[0-9]{1,20}$'),
    entries_until text CHECK (entries_until ~ '^[0-9]{1,20}$'),
    entries_after text CHECK (length(entries_after) BETWEEN 1 AND 2100),
    walked boolean NOT NULL DEFAULT false,
    entries_asked_after bigint CHECK (entries_asked_after >= 0),
    entries_not_asked bigint NOT NULL DEFAULT 0 CHECK (entries_not_asked >= 0),
    looked_after uuid,
    looked_until uuid,
    asks_failed smallint NOT NULL DEFAULT 0 CHECK (asks_failed BETWEEN 0 AND 8),
    moved_at timestamptz NOT NULL DEFAULT now(),
    lease_id uuid,
    leased_by text CHECK (length(leased_by) BETWEEN 1 AND 200),
    leased_until timestamptz,
    ledger_watermark text CHECK (ledger_watermark ~ '^[0-9]{1,20}$'),
    ledger_went_back boolean NOT NULL DEFAULT false,
    entries_walked bigint NOT NULL DEFAULT 0 CHECK (entries_walked >= 0),
    entries_of_remittances bigint NOT NULL DEFAULT 0 CHECK (entries_of_remittances >= 0),
    remittances_read bigint NOT NULL DEFAULT 0 CHECK (remittances_read >= 0),
    matched bigint NOT NULL DEFAULT 0 CHECK (matched >= 0),
    in_progress bigint NOT NULL DEFAULT 0 CHECK (in_progress >= 0),
    differing bigint NOT NULL DEFAULT 0 CHECK (differing >= 0),
    not_compared bigint NOT NULL DEFAULT 0 CHECK (not_compared >= 0),
    findings bigint CHECK (findings >= 0),
    result text CHECK (result IN ('PASS', 'MISMATCH', 'INCOMPLETE')),
    ended_at timestamptz,
    CONSTRAINT remittance_ledger_pass_staff_start_has_its_change CHECK (
        (started_by = 'STAFF') = (asked_by_change IS NOT NULL)
    ),
    CONSTRAINT remittance_ledger_pass_ends_whole CHECK (
        (phase = 'ENDED') = (ended_at IS NOT NULL)
        AND (ended_at IS NULL) = (result IS NULL)
        AND (ended_at IS NULL) = (findings IS NULL)
    ),
    CONSTRAINT remittance_ledger_pass_leased_whole CHECK (
        (lease_id IS NULL) = (leased_until IS NULL) AND (lease_id IS NULL) = (leased_by IS NULL)
    ),
    CONSTRAINT remittance_ledger_pass_not_leased_once_ended CHECK (ended_at IS NULL OR lease_id IS NULL),
    CONSTRAINT remittance_ledger_pass_walked_a_range CHECK (
        NOT walked OR (entries_from IS NOT NULL AND entries_until IS NOT NULL)
    ),
    CONSTRAINT remittance_ledger_pass_counts_each_remittance_once CHECK (
        remittances_read = matched + in_progress + differing + not_compared
    ),
    CONSTRAINT remittance_ledger_pass_counts_entries_it_walked CHECK (entries_of_remittances <= entries_walked),
    CONSTRAINT remittance_ledger_pass_result_says_what_was_shown CHECK (
        result IS NULL OR result = CASE
            WHEN stop_asked_by_change IS NOT NULL OR ledger_went_back OR NOT walked
                OR entries_until = entries_from OR entries_not_asked > 0 OR not_compared > 0 THEN 'INCOMPLETE'
            WHEN findings > 0 THEN 'MISMATCH'
            ELSE 'PASS'
        END
    )
);

CREATE UNIQUE INDEX remittance_ledger_pass_one_open ON remittance_ledger_pass ((true)) WHERE ended_at IS NULL;

CREATE TABLE remittance_ledger_finding (
    finding_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    named_id text NOT NULL CHECK (length(named_id) BETWEEN 1 AND 255),
    kind text NOT NULL CHECK (kind IN (
        'MISSING', 'UNEXPECTED', 'MISMATCH', 'NOT_COMPARED', 'ENTRY_WITHOUT_A_REMITTANCE'
    )),
    first_pass_id bigint NOT NULL REFERENCES remittance_ledger_pass,
    last_pass_id bigint NOT NULL REFERENCES remittance_ledger_pass,
    passes_seen bigint NOT NULL DEFAULT 1 CHECK (passes_seen > 0),
    first_seen_at timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz NOT NULL DEFAULT now(),
    remittance_service text CHECK (length(remittance_service) <= 2000),
    ledger text CHECK (length(ledger) <= 4000),
    cleared_pass_id bigint REFERENCES remittance_ledger_pass,
    cleared_at timestamptz,
    CONSTRAINT remittance_ledger_finding_cleared_by_a_pass CHECK ((cleared_pass_id IS NULL) = (cleared_at IS NULL)),
    CONSTRAINT remittance_ledger_finding_passes_in_order CHECK (
        last_pass_id >= first_pass_id AND (cleared_pass_id IS NULL OR cleared_pass_id >= last_pass_id)
    ),
    CONSTRAINT remittance_ledger_finding_seen_once_a_pass CHECK (passes_seen <= last_pass_id - first_pass_id + 1)
);

CREATE UNIQUE INDEX remittance_ledger_finding_open ON remittance_ledger_finding (named_id, kind)
    WHERE cleared_at IS NULL;

CREATE INDEX remittance_ledger_finding_left ON remittance_ledger_finding (last_pass_id, named_id)
    WHERE kind = 'NOT_COMPARED' AND cleared_at IS NULL;

CREATE INDEX remittance_ledger_finding_of_an_entry_alone ON remittance_ledger_finding (finding_id)
    WHERE kind = 'ENTRY_WITHOUT_A_REMITTANCE' AND cleared_at IS NULL;

CREATE INDEX remittance_ledger_finding_seen ON remittance_ledger_finding (last_pass_id) WHERE kind <> 'NOT_COMPARED';

CREATE INDEX remittance_ledger_finding_open_by_id ON remittance_ledger_finding (finding_id) WHERE cleared_at IS NULL;

CREATE TABLE remittance_ledger_finding_action (
    action_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    finding_id bigint NOT NULL REFERENCES remittance_ledger_finding,
    action text NOT NULL CHECK (action IN ('ACCEPT', 'WITHDRAW')),
    staff text NOT NULL CHECK (length(staff) BETWEEN 1 AND 200),
    reason_code text NOT NULL CHECK (length(reason_code) BETWEEN 1 AND 64),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 1000),
    reference text CHECK (length(reference) BETWEEN 1 AND 200),
    remittance_service text CHECK (length(remittance_service) <= 2000),
    ledger text CHECK (length(ledger) <= 4000),
    acted_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT remittance_ledger_finding_action_accepted_with_evidence
        CHECK (action <> 'ACCEPT' OR reference IS NOT NULL),
    CONSTRAINT remittance_ledger_finding_action_withdrawn_without_what_was_shown
        CHECK (action <> 'WITHDRAW' OR (remittance_service IS NULL AND ledger IS NULL))
);

CREATE INDEX remittance_ledger_finding_action_of_finding ON remittance_ledger_finding_action (finding_id, action_id);
