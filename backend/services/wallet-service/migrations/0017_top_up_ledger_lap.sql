SET LOCAL lock_timeout = '5s';

CREATE TABLE top_up_ledger_lap (
    lap_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    started_at timestamptz NOT NULL DEFAULT now(),
    moved_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    after_the_ledger_went_back boolean NOT NULL DEFAULT false,
    top_ups_until text NOT NULL CHECK (length(top_ups_until) <= 255),
    top_ups_read_to text NOT NULL DEFAULT '' CHECK (length(top_ups_read_to) <= 255),
    entries_until text CHECK (length(entries_until) BETWEEN 1 AND 2040),
    entries_read_to text CHECK (length(entries_read_to) BETWEEN 1 AND 2040),
    top_ups_read bigint NOT NULL DEFAULT 0 CHECK (top_ups_read >= 0),
    entries_read bigint NOT NULL DEFAULT 0 CHECK (entries_read >= 0),
    held_by text CHECK (length(held_by) BETWEEN 1 AND 4000),
    given_up_by text CHECK (length(given_up_by) BETWEEN 1 AND 4000),
    CONSTRAINT top_up_ledger_lap_stays_in_its_range CHECK (top_ups_read_to <= top_ups_until),
    CONSTRAINT top_up_ledger_lap_reads_the_top_ups_before_the_entries CHECK (
        top_ups_read_to = top_ups_until OR (entries_until IS NULL AND entries_read_to IS NULL AND entries_read = 0)
    ),
    CONSTRAINT top_up_ledger_lap_reads_entries_up_to_an_end CHECK (
        entries_read_to IS NULL OR entries_until IS NOT NULL
    ),
    CONSTRAINT top_up_ledger_lap_ends_read_or_given_up CHECK (
        (given_up_by IS NULL OR ended_at IS NOT NULL)
        AND (ended_at IS NULL OR given_up_by IS NOT NULL OR top_ups_read_to = top_ups_until)
    ),
    CONSTRAINT top_up_ledger_lap_is_not_held_once_ended CHECK (ended_at IS NULL OR held_by IS NULL)
);

CREATE UNIQUE INDEX top_up_ledger_lap_one_open ON top_up_ledger_lap ((true)) WHERE ended_at IS NULL;

ALTER TABLE top_up_ledger_pass
    ADD COLUMN lap_id bigint REFERENCES top_up_ledger_lap,
    ADD COLUMN lap_read_since timestamptz,
    ADD CONSTRAINT top_up_ledger_pass_reads_a_lap_since CHECK ((lap_id IS NULL) = (lap_read_since IS NULL));
