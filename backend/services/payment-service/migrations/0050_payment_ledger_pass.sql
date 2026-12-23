CREATE TABLE payment_ledger_pass (
    pass_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    started_at timestamptz NOT NULL DEFAULT now(),
    phase text NOT NULL DEFAULT 'LOOKING_BACK'
        CHECK (phase IN ('LOOKING_BACK', 'COMPARING', 'LOOKING_AGAIN', 'ENDED')),
    compare_from bigint NOT NULL,
    compare_until bigint NOT NULL,
    compared_to bigint NOT NULL,
    ceiling_id bigint NOT NULL,
    ceiling_read_at timestamptz NOT NULL,
    looked_after bigint NOT NULL DEFAULT 0 CHECK (looked_after >= 0),
    asks_failed smallint NOT NULL DEFAULT 0 CHECK (asks_failed BETWEEN 0 AND 8),
    steps bigint NOT NULL DEFAULT 0 CHECK (steps >= 0),
    moved_at timestamptz NOT NULL DEFAULT now(),
    lease_id uuid,
    leased_by text CHECK (length(leased_by) BETWEEN 1 AND 200),
    leased_until timestamptz,
    payments_read bigint NOT NULL DEFAULT 0 CHECK (payments_read >= 0),
    matched bigint NOT NULL DEFAULT 0 CHECK (matched >= 0),
    still_open bigint NOT NULL DEFAULT 0 CHECK (still_open >= 0),
    differing bigint NOT NULL DEFAULT 0 CHECK (differing >= 0),
    not_compared bigint NOT NULL DEFAULT 0 CHECK (not_compared >= 0),
    gave_up boolean NOT NULL DEFAULT false,
    findings bigint CHECK (findings >= 0),
    result text CHECK (result IN ('PASS', 'MISMATCH', 'INCOMPLETE')),
    ended_at timestamptz,
    CONSTRAINT payment_ledger_pass_stays_in_its_range CHECK (
        0 <= compare_from AND compare_from <= compared_to AND compared_to <= compare_until
        AND compare_until <= ceiling_id
    ),
    CONSTRAINT payment_ledger_pass_ends_whole CHECK (
        (phase = 'ENDED') = (ended_at IS NOT NULL)
        AND (ended_at IS NULL) = (result IS NULL)
        AND (ended_at IS NULL) = (findings IS NULL)
    ),
    CONSTRAINT payment_ledger_pass_leased_whole CHECK (
        (lease_id IS NULL) = (leased_until IS NULL) AND (lease_id IS NULL) = (leased_by IS NULL)
    ),
    CONSTRAINT payment_ledger_pass_not_leased_once_ended CHECK (ended_at IS NULL OR lease_id IS NULL),
    CONSTRAINT payment_ledger_pass_counts_each_payment_once CHECK (
        payments_read = matched + still_open + differing + not_compared
    ),
    CONSTRAINT payment_ledger_pass_gives_up_only_at_its_end CHECK (NOT gave_up OR ended_at IS NOT NULL),
    CONSTRAINT payment_ledger_pass_reaches_its_end_or_gave_up CHECK (
        ended_at IS NULL OR gave_up OR compared_to = compare_until
    ),
    CONSTRAINT payment_ledger_pass_result_says_what_was_shown CHECK (
        result IS NULL OR result = CASE
            WHEN gave_up OR not_compared > 0 THEN 'INCOMPLETE'
            WHEN findings > 0 THEN 'MISMATCH'
            ELSE 'PASS'
        END
    )
);

CREATE UNIQUE INDEX payment_ledger_pass_one_open ON payment_ledger_pass ((true)) WHERE ended_at IS NULL;

CREATE TABLE payment_ledger_finding (
    finding_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    payment_id bigint NOT NULL,
    kind text NOT NULL CHECK (kind IN (
        'PAYMENT_WITHOUT_A_DEBIT', 'DEBIT_OF_A_FAILED_PAYMENT', 'DEBIT_DIFFERS', 'DEBIT_WITHOUT_A_PAYMENT',
        'LEDGER_EVIDENCE_BROKEN', 'STILL_OPEN', 'NOT_COMPARED'
    )),
    first_pass_id bigint NOT NULL REFERENCES payment_ledger_pass,
    last_pass_id bigint NOT NULL REFERENCES payment_ledger_pass,
    passes_seen bigint NOT NULL DEFAULT 1 CHECK (passes_seen > 0),
    first_seen_at timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz NOT NULL DEFAULT now(),
    payment_service text NOT NULL CHECK (length(payment_service) <= 2000),
    ledger text NOT NULL CHECK (length(ledger) <= 4000),
    cleared_pass_id bigint REFERENCES payment_ledger_pass,
    cleared_at timestamptz,
    CONSTRAINT payment_ledger_finding_cleared_by_a_pass CHECK ((cleared_pass_id IS NULL) = (cleared_at IS NULL)),
    CONSTRAINT payment_ledger_finding_passes_in_order CHECK (
        last_pass_id >= first_pass_id AND (cleared_pass_id IS NULL OR cleared_pass_id >= last_pass_id)
    ),
    CONSTRAINT payment_ledger_finding_seen_once_a_pass CHECK (passes_seen <= last_pass_id - first_pass_id + 1)
);

CREATE UNIQUE INDEX payment_ledger_finding_open ON payment_ledger_finding (payment_id, kind)
    WHERE cleared_at IS NULL;

CREATE INDEX payment_ledger_finding_open_of_a_kind ON payment_ledger_finding (kind) WHERE cleared_at IS NULL;

CREATE INDEX payment_ledger_finding_left ON payment_ledger_finding (last_pass_id, payment_id)
    WHERE kind = 'NOT_COMPARED' AND cleared_at IS NULL;

CREATE INDEX payment_ledger_finding_seen ON payment_ledger_finding (last_pass_id)
    WHERE kind NOT IN ('STILL_OPEN', 'NOT_COMPARED');
