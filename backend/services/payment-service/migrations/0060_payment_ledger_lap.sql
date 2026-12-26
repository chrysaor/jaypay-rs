SET LOCAL lock_timeout = '5s';

CREATE TABLE payment_ledger_lap (
    lap_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    started_at timestamptz NOT NULL DEFAULT now(),
    moved_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    payments_until bigint NOT NULL,
    payments_read_to bigint NOT NULL DEFAULT 0,
    refunds_until bigint NOT NULL,
    refunds_read_to bigint NOT NULL DEFAULT 0,
    payments_read bigint NOT NULL DEFAULT 0 CHECK (payments_read >= 0),
    refunds_read bigint NOT NULL DEFAULT 0 CHECK (refunds_read >= 0),
    held_by text CHECK (length(held_by) BETWEEN 1 AND 4000),
    CONSTRAINT payment_ledger_lap_stays_in_its_range CHECK (
        0 <= payments_read_to AND payments_read_to <= payments_until
        AND 0 <= refunds_read_to AND refunds_read_to <= refunds_until
    ),
    CONSTRAINT payment_ledger_lap_reads_something CHECK (payments_until > 0 OR refunds_until > 0),
    CONSTRAINT payment_ledger_lap_ends_at_its_bounds CHECK (
        (ended_at IS NOT NULL) = (payments_read_to = payments_until AND refunds_read_to = refunds_until)
    ),
    CONSTRAINT payment_ledger_lap_is_not_held_once_ended CHECK (ended_at IS NULL OR held_by IS NULL)
);

CREATE UNIQUE INDEX payment_ledger_lap_one_open ON payment_ledger_lap ((true)) WHERE ended_at IS NULL;

ALTER TABLE payment_ledger_pass
    ADD COLUMN lap_id bigint REFERENCES payment_ledger_lap,
    ADD COLUMN lap_read_since timestamptz,
    ADD CONSTRAINT payment_ledger_pass_reads_a_lap_since CHECK ((lap_id IS NULL) = (lap_read_since IS NULL));
