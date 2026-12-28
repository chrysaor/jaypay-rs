SET LOCAL lock_timeout = '5s';

CREATE TABLE payout_batch (
    batch_id uuid PRIMARY KEY,
    merchant_id bigint NOT NULL CHECK (merchant_id > 0),
    payout_day date NOT NULL,
    amount bigint NOT NULL CHECK (amount > 0),
    payments bigint NOT NULL CHECK (payments > 0),
    made_at timestamptz NOT NULL,
    stored_at timestamptz NOT NULL DEFAULT now(),
    linked_to bigint CHECK (linked_to > 0),
    linked_payments bigint NOT NULL DEFAULT 0,
    linked_amount bigint NOT NULL DEFAULT 0,
    linked_at timestamptz,
    outcome text CHECK (outcome IN ('MOVED', 'REFUSED', 'CANCELLED')),
    concluded_at timestamptz,
    transaction_number bigint UNIQUE CHECK (transaction_number > 0),
    settled_to bigint CHECK (settled_to > 0),
    settled_payments bigint NOT NULL DEFAULT 0,
    settled_at timestamptz,
    return_told_at timestamptz,
    return_number bigint UNIQUE CHECK (return_number > 0),
    CONSTRAINT payout_batch_once_a_day UNIQUE (merchant_id, payout_day),
    CONSTRAINT payout_batch_linked_whole CHECK (linked_at IS NULL OR (linked_payments = payments AND linked_amount = amount)),
    CONSTRAINT payout_batch_settled_whole CHECK (settled_at IS NULL OR settled_payments = payments),
    CONSTRAINT payout_batch_settled_after_it_moved CHECK (settled_payments = 0 OR outcome IS NOT DISTINCT FROM 'MOVED'),
    CONSTRAINT payout_batch_concluded_whole CHECK ((outcome IS NULL) = (concluded_at IS NULL)),
    CONSTRAINT payout_batch_concluded_with_its_payments CHECK (outcome IS NULL OR linked_at IS NOT NULL),
    CONSTRAINT payout_batch_open_without_a_number CHECK (outcome IS NOT NULL OR transaction_number IS NULL),
    CONSTRAINT payout_batch_moved_under_a_number CHECK (outcome IS DISTINCT FROM 'MOVED' OR transaction_number IS NOT NULL),
    CONSTRAINT payout_batch_returned_after_it_moved CHECK (return_number IS NULL OR outcome IS NOT DISTINCT FROM 'MOVED')
);

CREATE INDEX payout_batch_to_follow ON payout_batch (batch_id)
    WHERE outcome IS NULL OR (outcome = 'MOVED' AND (settled_at IS NULL OR (return_told_at IS NOT NULL AND return_number IS NULL)));

CREATE TABLE payout_batch_payment (
    batch_id uuid NOT NULL REFERENCES payout_batch,
    payment_id bigint NOT NULL REFERENCES payment (payment_id),
    PRIMARY KEY (batch_id, payment_id)
);

CREATE INDEX payout_batch_payment_of_a_payment ON payout_batch_payment (payment_id);

CREATE TABLE payout_batch_wait (
    merchant_id bigint PRIMARY KEY CHECK (merchant_id > 0),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 100),
    since timestamptz NOT NULL,
    amount bigint NOT NULL CHECK (amount >= 0),
    waits_for uuid,
    noted_at timestamptz NOT NULL DEFAULT now()
);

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

INSERT INTO scheduled_job (job_name) VALUES ('pay-merchants-by-batch');
