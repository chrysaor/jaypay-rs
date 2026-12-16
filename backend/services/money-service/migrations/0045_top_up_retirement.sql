CREATE TABLE top_up_retirement (
    the_only_row boolean PRIMARY KEY DEFAULT true CHECK (the_only_row),
    retirement_id uuid NOT NULL UNIQUE,
    method text NOT NULL CHECK (method IN ('CERTIFIED', 'FRESH_INSTALL')),
    drain_version integer NOT NULL,
    admission_closed_at timestamptz NOT NULL,
    certified_at timestamptz NOT NULL DEFAULT now(),
    certified_by text NOT NULL,
    reason_code text NOT NULL,
    reason_note text NOT NULL,
    reason_reference text,
    drain jsonb NOT NULL,
    legacy_top_ups bigint NOT NULL CHECK (legacy_top_ups >= 0),
    notices_expected bigint NOT NULL CHECK (notices_expected >= 0),
    notice_set_digest text NOT NULL CHECK (notice_set_digest ~ '^[0-9a-f]{64}$'),
    notice_evidence_digest text NOT NULL CHECK (notice_evidence_digest ~ '^[0-9a-f]{64}$'),
    notice_evidence_reference text NOT NULL CHECK (btrim(notice_evidence_reference) <> '')
);
