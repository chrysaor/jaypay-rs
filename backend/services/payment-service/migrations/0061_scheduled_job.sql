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

INSERT INTO scheduled_job (job_name) VALUES ('check-payments-against-the-ledger');

ALTER TABLE payment_ledger_pass
    ADD COLUMN started_by text NOT NULL DEFAULT 'TIMER',
    ADD COLUMN asked_by_change bigint REFERENCES scheduled_job_change,
    ADD COLUMN stop_asked_by_change bigint REFERENCES scheduled_job_change,
    ADD CONSTRAINT payment_ledger_pass_started_by_the_timer_or_staff CHECK (started_by IN ('TIMER', 'STAFF')) NOT VALID,
    ADD CONSTRAINT payment_ledger_pass_staff_start_has_its_change CHECK (
        (started_by = 'STAFF') = (asked_by_change IS NOT NULL)
    ) NOT VALID;
