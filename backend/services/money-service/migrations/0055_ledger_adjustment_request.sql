CREATE TABLE ledger_adjustment_request (
    request_id uuid PRIMARY KEY,
    path text NOT NULL CHECK (path IN ('ALONE', 'APPROVAL')),
    approval_id bigint UNIQUE REFERENCES approval_request,
    digest_version smallint NOT NULL CHECK (digest_version > 0),
    body_digest text NOT NULL,
    staff text NOT NULL,
    amount bigint NOT NULL CHECK (amount > 0),
    asked_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT adjustment_request_path_has_its_approval CHECK ((path = 'APPROVAL') = (approval_id IS NOT NULL)),
    CONSTRAINT adjustment_request_path UNIQUE (request_id, path),
    CONSTRAINT adjustment_request_approval UNIQUE (request_id, approval_id)
);

ALTER TABLE ledger_adjustment
    ADD COLUMN request_id uuid UNIQUE,
    ADD COLUMN request_path text,
    ADD CONSTRAINT adjustment_of_a_request_names_its_path
        CHECK ((request_id IS NULL) = (request_path IS NULL)),
    ADD CONSTRAINT adjustment_of_a_request_alone_has_no_approval
        CHECK (request_path IS DISTINCT FROM 'ALONE' OR approval_id IS NULL),
    ADD CONSTRAINT adjustment_of_a_request_approved_has_its_approval
        CHECK (request_path IS DISTINCT FROM 'APPROVAL' OR approval_id IS NOT NULL),
    ADD CONSTRAINT adjustment_request_path_fk
        FOREIGN KEY (request_id, request_path) REFERENCES ledger_adjustment_request (request_id, path),
    ADD CONSTRAINT adjustment_request_approval_fk
        FOREIGN KEY (request_id, approval_id) REFERENCES ledger_adjustment_request (request_id, approval_id);
