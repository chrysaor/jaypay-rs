CREATE TABLE top_up_ledger_to_compare (
    request_id text PRIMARY KEY,
    listed_at timestamptz NOT NULL DEFAULT now()
);

INSERT INTO top_up_ledger_to_compare (request_id)
SELECT request_id FROM top_up WHERE copied_status IS NULL;

CREATE TABLE top_up_ledger_place (
    only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    walk_from text CHECK (walk_from ~ '^[0-9]{1,20}$'),
    ledger_incarnation text CHECK (length(ledger_incarnation) BETWEEN 1 AND 100),
    moved_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT top_up_ledger_place_names_the_ledger_of_its_place CHECK (
        walk_from IS NOT NULL OR ledger_incarnation IS NULL
    )
);

INSERT INTO top_up_ledger_place DEFAULT VALUES;

ALTER TABLE top_up_ledger_pass
    ADD COLUMN entries_from text CHECK (entries_from ~ '^[0-9]{1,20}$'),
    ADD COLUMN entries_until text CHECK (entries_until ~ '^[0-9]{1,20}$'),
    ADD COLUMN entries_after text CHECK (length(entries_after) BETWEEN 1 AND 2100),
    ADD COLUMN walked boolean NOT NULL DEFAULT false,
    ADD COLUMN entries_asked_after bigint CHECK (entries_asked_after >= 0),
    ADD COLUMN entries_not_asked bigint NOT NULL DEFAULT 0 CHECK (entries_not_asked >= 0),
    ADD COLUMN looked_after text CHECK (length(looked_after) <= 255),
    ADD COLUMN looked_until text CHECK (length(looked_until) <= 255),
    ADD COLUMN own_moved_at timestamptz,
    ADD CONSTRAINT top_up_ledger_pass_walked_a_range CHECK (
        NOT walked OR (entries_from IS NOT NULL AND entries_until IS NOT NULL)
    );

ALTER TABLE top_up_ledger_finding
    DROP CONSTRAINT top_up_ledger_finding_request_id_check,
    ADD CONSTRAINT top_up_ledger_finding_names_what_an_entry_names CHECK (length(request_id) <= 255) NOT VALID;
