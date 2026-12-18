CREATE TABLE payout_authority (
    only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    state text NOT NULL CHECK (state IN ('LEGACY', 'CUTOVER', 'MONEY')),
    cutover_id uuid,
    source jsonb,
    source_digest text,
    environment text,
    paused_at timestamptz,
    paused_by text,
    pause_reason_code text,
    pause_reason text,
    pause_reference text,
    evidence jsonb,
    held_at timestamptz,
    held_by text,
    hold_reason text,
    activation jsonb,
    finalized_at timestamptz,
    finalized_by text,
    CONSTRAINT payout_authority_legacy_has_no_cutover CHECK (
        (state = 'LEGACY') = (cutover_id IS NULL)
    ),
    CONSTRAINT payout_authority_cutover_is_whole CHECK (
        cutover_id IS NULL
        OR (source IS NOT NULL AND source_digest IS NOT NULL AND environment IS NOT NULL
            AND paused_at IS NOT NULL AND paused_by IS NOT NULL AND pause_reason_code IS NOT NULL)
    ),
    CONSTRAINT payout_authority_money_has_its_activation CHECK (
        (state = 'MONEY') = (activation IS NOT NULL)
        AND (activation IS NULL) = (finalized_at IS NULL)
        AND (activation IS NULL) = (finalized_by IS NULL)
    ),
    CONSTRAINT payout_authority_hold_is_whole CHECK (
        (held_at IS NULL) = (held_by IS NULL) AND (held_at IS NULL) = (hold_reason IS NULL)
    )
);

INSERT INTO payout_authority (state) VALUES ('LEGACY');

CREATE TABLE payout_authority_change (
    change_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    cutover_id uuid NOT NULL,
    change text NOT NULL CHECK (change IN (
        'PAUSED', 'RESUMED', 'HELD', 'HOLD_RELEASED', 'PERMITS_RETIRED',
        'ACTIVATION_REFUSED', 'FINALIZED'
    )),
    staff text NOT NULL,
    detail jsonb NOT NULL,
    changed_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE payout_effect_permit (
    permit_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    effect text NOT NULL CHECK (effect IN ('LEDGER_ENTRY', 'BANK_SEND')),
    payment_id bigint NOT NULL,
    request_id text NOT NULL,
    executor text NOT NULL,
    opened_at timestamptz NOT NULL DEFAULT now(),
    closed_at timestamptz,
    closed_as text CHECK (closed_as IN ('RETURNED', 'ANSWERED_LATER', 'HELD_BY_THE_RECEIVER', 'RETIRED_BY_STAFF')),
    CONSTRAINT payout_effect_permit_closed_whole CHECK ((closed_at IS NULL) = (closed_as IS NULL))
);

CREATE INDEX payout_effect_permit_open ON payout_effect_permit (effect, request_id) WHERE closed_at IS NULL;

CREATE TABLE payout_handover_receipt (
    cutover_id uuid NOT NULL,
    command_key text NOT NULL,
    block_id bigint NOT NULL,
    outcome text NOT NULL,
    scope text NOT NULL,
    merchant_id text,
    cause text NOT NULL,
    incarnation text NOT NULL,
    revision bigint NOT NULL,
    kept_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (cutover_id, command_key)
);
