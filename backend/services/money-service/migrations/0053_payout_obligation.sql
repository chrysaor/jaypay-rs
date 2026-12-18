CREATE TABLE payout_obligation (
    payment_id bigint PRIMARY KEY,
    debit_request_id varchar(255) NOT NULL UNIQUE,
    entry_key varchar(255) NOT NULL UNIQUE REFERENCES ledger_entry,
    merchant_id bigint NOT NULL,
    currency text NOT NULL DEFAULT 'KRW' CHECK (currency = 'KRW'),
    owed bigint NOT NULL CHECK (owed > 0),
    offset_kept bigint NOT NULL CHECK (offset_kept >= 0 AND offset_kept <= owed),
    sent bigint NOT NULL,
    fee bigint CHECK (fee >= 0),
    provenance text NOT NULL CHECK (provenance IN ('LIVE', 'PRE_ENFORCEMENT', 'VERIFIED_LEGACY')),
    control_incarnation uuid,
    control_revision bigint,
    recorded_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT payout_obligation_sent_is_owed_less_the_offset CHECK (sent = owed - offset_kept),
    CONSTRAINT payout_obligation_control_whole
        CHECK ((control_incarnation IS NULL) = (control_revision IS NULL)),
    CONSTRAINT payout_obligation_control_only_of_a_live_one
        CHECK ((provenance = 'LIVE') = (control_revision IS NOT NULL))
);

CREATE TABLE payout_obligation_unproven (
    entry_key varchar(255) PRIMARY KEY REFERENCES ledger_entry,
    reason text NOT NULL CHECK (reason IN (
        'KEY_NOT_OF_A_PAYMENT', 'NO_DEBIT_UNDER_THE_PAYMENT', 'DEBIT_DOES_NOT_BACK_THE_PAYOUT',
        'COMMAND_RECORDED_OTHERWISE', 'DEBIT_OF_ANOTHER_OBLIGATION', 'ENTRY_NOT_A_PAYOUT'
    )),
    seen_at timestamptz NOT NULL DEFAULT now()
);
