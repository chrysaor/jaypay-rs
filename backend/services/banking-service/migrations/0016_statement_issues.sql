SET LOCAL lock_timeout = '5s';

ALTER TABLE bank_statement
    ADD COLUMN document text,
    ADD COLUMN bank_sequence integer,
    ADD COLUMN digest bytea,
    ADD COLUMN control_credits numeric(39, 0),
    ADD COLUMN control_debits numeric(39, 0),
    ADD CONSTRAINT bank_statement_names_its_issue_whole CHECK (
        num_nonnulls(document, bank_sequence, digest, control_credits, control_debits) IN (0, 5)
    ),
    ADD CONSTRAINT bank_statement_names_an_issue_of_the_bank CHECK (
        btrim(document) <> '' AND bank_sequence > 0 AND octet_length(digest) = 32
        AND control_credits >= 0 AND control_debits >= 0
    );

CREATE TABLE bank_statement_issue (
    account text NOT NULL,
    day date NOT NULL,
    sequence integer NOT NULL CHECK (sequence > 0),
    document text NOT NULL UNIQUE CHECK (btrim(document) <> ''),
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    closing_balance bigint NOT NULL,
    first_listed_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account, day, sequence)
);

CREATE TABLE bank_statement_listed_day (
    account text NOT NULL,
    day date NOT NULL,
    asked_at timestamptz NOT NULL,
    heard_at timestamptz NOT NULL,
    PRIMARY KEY (account, day)
);

CREATE TABLE bank_statement_list_unanswered (
    account text NOT NULL,
    day date NOT NULL,
    unanswered_since timestamptz NOT NULL,
    tried_at timestamptz NOT NULL,
    PRIMARY KEY (account, day)
);

CREATE TABLE bank_statement_disagreement (
    disagreement_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account text NOT NULL,
    day date NOT NULL,
    said_by text NOT NULL CHECK (said_by IN ('LIST', 'STATEMENT')),
    kind text NOT NULL CHECK (kind IN (
        'LIST_WITHOUT_OUR_STATEMENT', 'LIST_TAKES_BACK', 'STATEMENT_IS_OLDER',
        'ONE_ISSUE_TWO_CONTENTS'
    )),
    said_document text,
    said_sequence integer,
    said_digest bytea,
    said_closing_balance bigint,
    held_day date NOT NULL,
    held_document text NOT NULL,
    held_sequence integer NOT NULL,
    held_digest bytea NOT NULL,
    held_closing_balance bigint NOT NULL,
    disagreeing_since timestamptz NOT NULL,
    first_seen_at timestamptz NOT NULL,
    last_seen_at timestamptz NOT NULL,
    times_seen integer NOT NULL DEFAULT 1,
    resolved_at timestamptz,
    resolution text CHECK (resolution IN ('AGREES', 'SAID_OTHERWISE')),
    CHECK ((resolved_at IS NULL) = (resolution IS NULL)),
    CHECK (num_nonnulls(said_document, said_sequence, said_digest, said_closing_balance) IN (0, 4))
);

CREATE UNIQUE INDEX bank_statement_disagreement_open_once
    ON bank_statement_disagreement (account, day, said_by) WHERE resolved_at IS NULL;

CREATE TABLE pretend_bank_statement_issue (
    account text NOT NULL,
    day date NOT NULL,
    sequence integer NOT NULL CHECK (sequence > 0),
    document text NOT NULL UNIQUE,
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    closing_balance bigint NOT NULL,
    issued_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account, day, sequence)
);
