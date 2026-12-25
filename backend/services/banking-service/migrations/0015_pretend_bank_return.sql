SET LOCAL lock_timeout = '5s';

CREATE TABLE pretend_bank_return (
    original_number bigint NOT NULL REFERENCES pretend_bank_received_transfer (transaction_number),
    return_number bigint PRIMARY KEY REFERENCES pretend_bank_received_transfer (transaction_number),
    CHECK (original_number > 0 AND return_number > 0 AND original_number <> return_number)
);

CREATE INDEX pretend_bank_return_by_original ON pretend_bank_return (original_number);
