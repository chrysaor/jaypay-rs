SET LOCAL lock_timeout = '5s';

ALTER TABLE bank_statement
    ADD COLUMN document text,
    ADD COLUMN bank_sequence integer,
    ADD COLUMN control_credits numeric(39, 0),
    ADD COLUMN control_debits numeric(39, 0),
    ADD CONSTRAINT bank_statement_names_its_issue_whole CHECK (
        num_nonnulls(document, bank_sequence, control_credits, control_debits) IN (0, 4)
    ),
    ADD CONSTRAINT bank_statement_names_an_issue_of_the_bank CHECK (
        btrim(document) <> '' AND bank_sequence > 0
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

CREATE TABLE bank_statement_issue_list (
    list_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account text NOT NULL,
    from_day date NOT NULL,
    to_day date NOT NULL,
    listed_at timestamptz NOT NULL DEFAULT now(),
    CHECK (from_day <= to_day)
);

CREATE INDEX bank_statement_issue_list_of_days ON bank_statement_issue_list (account, to_day);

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
