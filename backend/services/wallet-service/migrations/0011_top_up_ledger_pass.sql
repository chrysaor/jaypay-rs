CREATE TABLE top_up_ledger_pass (
    pass_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    started_at timestamptz NOT NULL DEFAULT now(),
    phase text NOT NULL DEFAULT 'WALKING'
        CHECK (phase IN ('WALKING', 'COMPARING', 'LOOKING_AGAIN', 'ENDED')),
    walk_after text CHECK (length(walk_after) BETWEEN 1 AND 2040),
    walk_until text CHECK (length(walk_until) BETWEEN 1 AND 2040),
    walk_verified boolean NOT NULL DEFAULT false,
    compare_after text CHECK (length(compare_after) BETWEEN 1 AND 255),
    compare_until text CHECK (length(compare_until) BETWEEN 1 AND 255),
    asks_failed smallint NOT NULL DEFAULT 0 CHECK (asks_failed BETWEEN 0 AND 8),
    moved_at timestamptz NOT NULL DEFAULT now(),
    lease_id uuid,
    leased_by text CHECK (length(leased_by) BETWEEN 1 AND 200),
    leased_until timestamptz,
    ledger_watermark text CHECK (ledger_watermark ~ '^[0-9]{1,20}$'),
    ledger_went_back boolean NOT NULL DEFAULT false,
    entries_walked bigint NOT NULL DEFAULT 0 CHECK (entries_walked >= 0),
    entries_of_top_ups bigint NOT NULL DEFAULT 0 CHECK (entries_of_top_ups >= 0),
    top_ups_read bigint NOT NULL DEFAULT 0 CHECK (top_ups_read >= 0),
    matched bigint NOT NULL DEFAULT 0 CHECK (matched >= 0),
    in_progress bigint NOT NULL DEFAULT 0 CHECK (in_progress >= 0),
    refused bigint NOT NULL DEFAULT 0 CHECK (refused >= 0),
    differing bigint NOT NULL DEFAULT 0 CHECK (differing >= 0),
    not_compared bigint NOT NULL DEFAULT 0 CHECK (not_compared >= 0),
    findings bigint CHECK (findings >= 0),
    result text CHECK (result IN ('PASS', 'MISMATCH', 'INCOMPLETE')),
    ended_at timestamptz,
    CONSTRAINT top_up_ledger_pass_ends_whole CHECK (
        (phase = 'ENDED') = (ended_at IS NOT NULL)
        AND (ended_at IS NULL) = (result IS NULL)
        AND (ended_at IS NULL) = (findings IS NULL)
    ),
    CONSTRAINT top_up_ledger_pass_leased_whole CHECK (
        (lease_id IS NULL) = (leased_until IS NULL) AND (lease_id IS NULL) = (leased_by IS NULL)
    ),
    CONSTRAINT top_up_ledger_pass_not_leased_once_ended CHECK (ended_at IS NULL OR lease_id IS NULL),
    CONSTRAINT top_up_ledger_pass_walks_before_it_compares CHECK (
        phase <> 'WALKING' OR (compare_after IS NULL AND compare_until IS NULL)
    ),
    CONSTRAINT top_up_ledger_pass_counts_each_top_up_once CHECK (
        top_ups_read = matched + in_progress + refused + differing + not_compared
    ),
    CONSTRAINT top_up_ledger_pass_counts_entries_it_walked CHECK (entries_of_top_ups <= entries_walked),
    CONSTRAINT top_up_ledger_pass_result_says_what_was_shown CHECK (
        result IS NULL OR result = CASE
            WHEN ledger_went_back OR NOT walk_verified OR not_compared > 0 THEN 'INCOMPLETE'
            WHEN findings > 0 THEN 'MISMATCH'
            ELSE 'PASS'
        END
    )
);

CREATE UNIQUE INDEX top_up_ledger_pass_one_open ON top_up_ledger_pass ((true)) WHERE ended_at IS NULL;

CREATE TABLE top_up_ledger_finding (
    finding_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    request_id text NOT NULL CHECK (length(request_id) BETWEEN 1 AND 255),
    kind text NOT NULL CHECK (kind IN (
        'MISSING', 'UNEXPECTED', 'MISMATCH', 'LEDGER_RECORDS_DISAGREE', 'WALLET_RECORDS_DISAGREE',
        'NOT_COMPARED', 'ENTRY_WITHOUT_A_TOP_UP'
    )),
    first_pass_id bigint NOT NULL REFERENCES top_up_ledger_pass,
    last_pass_id bigint NOT NULL REFERENCES top_up_ledger_pass,
    passes_seen bigint NOT NULL DEFAULT 1 CHECK (passes_seen > 0),
    first_seen_at timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz NOT NULL DEFAULT now(),
    wallet_service text CHECK (length(wallet_service) <= 2000),
    ledger text CHECK (length(ledger) <= 4000),
    cleared_pass_id bigint REFERENCES top_up_ledger_pass,
    cleared_at timestamptz,
    CONSTRAINT top_up_ledger_finding_cleared_by_a_pass CHECK ((cleared_pass_id IS NULL) = (cleared_at IS NULL)),
    CONSTRAINT top_up_ledger_finding_passes_in_order CHECK (
        last_pass_id >= first_pass_id AND (cleared_pass_id IS NULL OR cleared_pass_id >= last_pass_id)
    ),
    CONSTRAINT top_up_ledger_finding_seen_once_a_pass CHECK (passes_seen <= last_pass_id - first_pass_id + 1)
);

CREATE UNIQUE INDEX top_up_ledger_finding_open ON top_up_ledger_finding (request_id, kind)
    WHERE cleared_at IS NULL;

CREATE INDEX top_up_ledger_finding_left ON top_up_ledger_finding (last_pass_id, request_id)
    WHERE kind = 'NOT_COMPARED' AND cleared_at IS NULL;

CREATE INDEX top_up_ledger_finding_of_an_entry_alone ON top_up_ledger_finding (last_pass_id, finding_id)
    WHERE kind = 'ENTRY_WITHOUT_A_TOP_UP' AND cleared_at IS NULL;

CREATE INDEX top_up_ledger_finding_seen ON top_up_ledger_finding (last_pass_id) WHERE kind <> 'NOT_COMPARED';
