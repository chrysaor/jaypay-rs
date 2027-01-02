SET LOCAL lock_timeout = '5s';

LOCK TABLE public.ledger_reconciliation_run, public.ledger_reconciliation_total IN ACCESS EXCLUSIVE MODE;

CREATE TABLE public.ledger_prefix (
    prefix_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    built_on_prefix_id bigint REFERENCES public.ledger_prefix,
    root_prefix_id bigint REFERENCES public.ledger_prefix,
    origin text NOT NULL CHECK (origin IN ('FULL', 'INCREMENT')),
    watermark xid8 NOT NULL,
    entries bigint NOT NULL CHECK (entries >= 0),
    run_id bigint NOT NULL REFERENCES public.ledger_reconciliation_run,
    incarnation uuid,
    system_identifier text,
    timeline bigint,
    algorithm_version integer CHECK (algorithm_version > 0),
    written_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT ledger_prefix_has_one_next UNIQUE (built_on_prefix_id),
    CONSTRAINT ledger_prefix_one_of_a_reading UNIQUE (run_id),
    CONSTRAINT ledger_prefix_is_a_root_or_an_increment CHECK (
        (origin = 'FULL' AND num_nonnulls(built_on_prefix_id, root_prefix_id) = 0
            AND num_nulls(incarnation, algorithm_version) = 0)
        OR (origin = 'INCREMENT' AND num_nulls(built_on_prefix_id, root_prefix_id) = 0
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
    root_prefix_id bigint NOT NULL REFERENCES public.ledger_prefix,
    from_prefix_id bigint NOT NULL REFERENCES public.ledger_prefix,
    to_prefix_id bigint NOT NULL REFERENCES public.ledger_prefix,
    business_date date NOT NULL,
    checked_by text NOT NULL CHECK (checked_by IN ('DAY_RECOUNT', 'FULL_READING')),
    agrees boolean NOT NULL,
    lines_recounted bigint NOT NULL CHECK (lines_recounted >= 0),
    entries_recounted bigint NOT NULL CHECK (entries_recounted >= 0),
    run_id bigint NOT NULL REFERENCES public.ledger_reconciliation_run,
    sealed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT ledger_seal_one_of_a_day UNIQUE (root_prefix_id, business_date, checked_by),
    CONSTRAINT ledger_seal_ends_where_it_starts_or_later
        CHECK (from_prefix_id BETWEEN root_prefix_id AND to_prefix_id)
);

ALTER TABLE public.ledger_reconciliation_run
    ADD COLUMN built_on_prefix_id bigint REFERENCES public.ledger_prefix,
    ADD COLUMN increment_lines bigint,
    ADD COLUMN tail_lines bigint,
    ADD COLUMN sums_agree boolean,
    ADD CONSTRAINT ledger_reconciliation_run_counts_what_it_read
        CHECK (increment_lines >= 0 AND tail_lines >= 0) NOT VALID;

ALTER TABLE public.ledger_reconciliation_total
    ADD COLUMN prefix_total numeric,
    ADD COLUMN prefix_lines bigint,
    ADD CONSTRAINT ledger_reconciliation_total_prefix_is_whole CHECK (
        (prefix_total IS NULL) = (prefix_lines IS NULL)
        AND (prefix_lines IS NULL OR prefix_lines BETWEEN 0 AND lines)
    ) NOT VALID;

GRANT SELECT, INSERT ON public.ledger_prefix, public.ledger_seal TO money_service;
GRANT SELECT, INSERT, UPDATE, DELETE ON public.ledger_account_sum TO money_service;
