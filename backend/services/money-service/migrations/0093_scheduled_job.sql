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

INSERT INTO scheduled_job (job_name) VALUES ('post-the-payments-of-batches');

CREATE TABLE scheduled_job_run (
    run_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    job_name text NOT NULL REFERENCES scheduled_job,
    slot_start timestamptz,
    slots_passed_over bigint NOT NULL DEFAULT 0 CHECK (slots_passed_over >= 0),
    started_by text NOT NULL CHECK (started_by IN ('TIMER', 'STAFF')),
    asked_by_change bigint REFERENCES scheduled_job_change,
    stop_asked_by_change bigint REFERENCES scheduled_job_change,
    started_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    moved_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    lease_id uuid,
    leased_by text CHECK (length(leased_by) BETWEEN 1 AND 200),
    leased_until timestamptz,
    done bigint NOT NULL DEFAULT 0 CHECK (done >= 0),
    result text CHECK (result IN ('DONE', 'STOPPED', 'FAILED')),
    failure text CHECK (length(failure) BETWEEN 1 AND 1000),
    ended_at timestamptz,
    CONSTRAINT scheduled_job_run_ends_whole CHECK ((ended_at IS NULL) = (result IS NULL)),
    CONSTRAINT scheduled_job_run_leased_whole CHECK ((lease_id IS NULL) = (leased_by IS NULL) AND (lease_id IS NULL) = (leased_until IS NULL)),
    CONSTRAINT scheduled_job_run_not_leased_once_ended CHECK (ended_at IS NULL OR lease_id IS NULL),
    CONSTRAINT scheduled_job_run_timer_has_its_slot CHECK ((started_by = 'TIMER') = (slot_start IS NOT NULL)),
    CONSTRAINT scheduled_job_run_staff_start_has_its_change CHECK ((started_by = 'STAFF') = (asked_by_change IS NOT NULL)),
    CONSTRAINT scheduled_job_run_only_a_failure_says_why CHECK ((result IS NOT DISTINCT FROM 'FAILED') = (failure IS NOT NULL))
);

CREATE UNIQUE INDEX scheduled_job_run_one_open ON scheduled_job_run (job_name) WHERE ended_at IS NULL;
CREATE UNIQUE INDEX scheduled_job_run_once_a_slot ON scheduled_job_run (job_name, slot_start) WHERE slot_start IS NOT NULL;

GRANT SELECT, UPDATE ON scheduled_job TO money_service;
GRANT SELECT, INSERT ON scheduled_job_change TO money_service;
GRANT SELECT, INSERT, UPDATE ON scheduled_job_run TO money_service;
