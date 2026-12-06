CREATE TABLE pretend_bank_received_transfer (
    request_id varchar(64) PRIMARY KEY,
    bank_decision varchar(16) NOT NULL,
    money_moved boolean NOT NULL,
    refusal_code varchar(32),
    refusal_message varchar(255),
    received_at timestamp(6) with time zone NOT NULL DEFAULT now()
);
