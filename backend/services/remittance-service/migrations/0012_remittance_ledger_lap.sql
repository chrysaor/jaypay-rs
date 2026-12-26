SET LOCAL lock_timeout = '5s';

CREATE TABLE remittance_ledger_lap (
    lap_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    started_at timestamptz NOT NULL DEFAULT now(),
    moved_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    after_the_ledger_went_back boolean NOT NULL DEFAULT false,
    remittances_until uuid,
    remittances_read_to uuid,
    remittances_read bigint NOT NULL DEFAULT 0 CHECK (remittances_read >= 0),
    held_by text CHECK (length(held_by) BETWEEN 1 AND 4000),
    given_up_by text CHECK (length(given_up_by) BETWEEN 1 AND 4000),
    CONSTRAINT remittance_ledger_lap_stays_in_its_range CHECK (
        remittances_read_to IS NULL
        OR (remittances_until IS NOT NULL AND remittances_read_to <= remittances_until)
    ),
    CONSTRAINT remittance_ledger_lap_ends_read_or_given_up CHECK (
        (given_up_by IS NULL OR ended_at IS NOT NULL)
        AND (ended_at IS NULL OR given_up_by IS NOT NULL OR remittances_read_to IS NOT DISTINCT FROM remittances_until)
    ),
    CONSTRAINT remittance_ledger_lap_is_not_held_once_ended CHECK (ended_at IS NULL OR held_by IS NULL)
);

CREATE UNIQUE INDEX remittance_ledger_lap_one_open ON remittance_ledger_lap ((true)) WHERE ended_at IS NULL;

ALTER TABLE remittance_ledger_pass
    ADD COLUMN lap_id bigint REFERENCES remittance_ledger_lap,
    ADD COLUMN lap_read_since timestamptz,
    ADD CONSTRAINT remittance_ledger_pass_reads_a_lap_since CHECK ((lap_id IS NULL) = (lap_read_since IS NULL));
