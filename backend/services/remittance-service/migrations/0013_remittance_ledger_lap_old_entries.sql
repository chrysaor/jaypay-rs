SET LOCAL lock_timeout = '5s';

ALTER TABLE remittance_ledger_lap
    ADD COLUMN entries_until text CHECK (length(entries_until) BETWEEN 1 AND 2040),
    ADD COLUMN entries_read_to text CHECK (length(entries_read_to) BETWEEN 1 AND 2040),
    ADD COLUMN entries_read bigint NOT NULL DEFAULT 0 CHECK (entries_read >= 0),
    ADD CONSTRAINT remittance_ledger_lap_reads_the_remittances_before_the_entries CHECK (
        remittances_read_to IS NOT DISTINCT FROM remittances_until
        OR (entries_until IS NULL AND entries_read_to IS NULL AND entries_read = 0)
    ),
    ADD CONSTRAINT remittance_ledger_lap_reads_entries_up_to_an_end CHECK (
        entries_read_to IS NULL OR entries_until IS NOT NULL
    );
