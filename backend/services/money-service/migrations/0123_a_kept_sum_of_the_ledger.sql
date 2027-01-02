SET LOCAL lock_timeout = '5s';

LOCK TABLE public.ledger_reconciliation_run, public.ledger_reconciliation_total IN ACCESS EXCLUSIVE MODE;

CREATE TABLE public.ledger_kept_sum (
    kept_sum_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    built_on_kept_sum_id bigint REFERENCES public.ledger_kept_sum,
    root_kept_sum_id bigint REFERENCES public.ledger_kept_sum,
    entries bigint NOT NULL CHECK (entries >= 0),
    run_id bigint NOT NULL REFERENCES public.ledger_reconciliation_run,
    incarnation uuid,
    system_identifier text,
    timeline bigint,
    algorithm_version integer CHECK (algorithm_version > 0),
    written_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT ledger_kept_sum_has_one_next UNIQUE (built_on_kept_sum_id),
    CONSTRAINT ledger_kept_sum_one_of_a_reading UNIQUE (run_id),
    CONSTRAINT ledger_kept_sum_is_a_root_or_an_increment CHECK (
        (num_nonnulls(built_on_kept_sum_id, root_kept_sum_id) = 0
            AND num_nulls(incarnation, algorithm_version) = 0)
        OR (num_nulls(built_on_kept_sum_id, root_kept_sum_id) = 0
            AND num_nonnulls(incarnation, system_identifier, timeline, algorithm_version) = 0)
    )
);

CREATE TABLE public.ledger_account_sum (
    account_type text NOT NULL CHECK (length(account_type) BETWEEN 1 AND 100),
    account_owner text NOT NULL,
    currency text NOT NULL CHECK (currency ~ '^[A-Z]{3}$'),
    total numeric NOT NULL,
    opened_at timestamptz NOT NULL,
    PRIMARY KEY (account_type, account_owner, currency),
    CONSTRAINT ledger_account_sum_is_not_zero CHECK (total <> 0)
);

CREATE TABLE public.ledger_seal (
    seal_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    root_kept_sum_id bigint NOT NULL REFERENCES public.ledger_kept_sum,
    from_kept_sum_id bigint NOT NULL REFERENCES public.ledger_kept_sum,
    to_kept_sum_id bigint NOT NULL REFERENCES public.ledger_kept_sum,
    business_date date NOT NULL,
    checked_by text NOT NULL CHECK (checked_by IN ('DAY_RECOUNT', 'FULL_READING')),
    agrees boolean NOT NULL,
    lines_recounted bigint NOT NULL CHECK (lines_recounted >= 0),
    entries_recounted bigint NOT NULL CHECK (entries_recounted >= 0),
    run_id bigint NOT NULL REFERENCES public.ledger_reconciliation_run,
    sealed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT ledger_seal_ends_where_it_starts_or_later
        CHECK (from_kept_sum_id BETWEEN root_kept_sum_id AND to_kept_sum_id)
);

CREATE UNIQUE INDEX ledger_seal_one_of_a_day
    ON public.ledger_seal (root_kept_sum_id, business_date, checked_by) WHERE agrees;

ALTER TABLE public.ledger_reconciliation_run
    ADD COLUMN built_on_kept_sum_id bigint REFERENCES public.ledger_kept_sum,
    ADD COLUMN increment_lines bigint,
    ADD COLUMN tail_lines bigint,
    ADD COLUMN sums_agree boolean,
    ADD CONSTRAINT ledger_reconciliation_run_counts_what_it_read
        CHECK (increment_lines >= 0 AND tail_lines >= 0) NOT VALID;

ALTER TABLE public.ledger_reconciliation_total
    ADD COLUMN kept_total numeric,
    ADD COLUMN kept_lines bigint,
    ADD CONSTRAINT ledger_reconciliation_total_kept_part_is_whole CHECK (
        (kept_total IS NULL) = (kept_lines IS NULL)
        AND (kept_lines IS NULL OR kept_lines BETWEEN 0 AND lines)
    ) NOT VALID;

GRANT SELECT, INSERT ON public.ledger_kept_sum, public.ledger_seal TO money_service;
GRANT SELECT, INSERT, UPDATE, DELETE ON public.ledger_account_sum TO money_service;
