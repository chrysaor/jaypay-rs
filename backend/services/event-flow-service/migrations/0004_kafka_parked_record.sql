CREATE TABLE kafka_parked_record (
    consumer_group text NOT NULL,
    topic text NOT NULL,
    kafka_partition integer NOT NULL,
    kafka_offset bigint NOT NULL,
    record_value bytea,
    error text NOT NULL,
    tries integer NOT NULL,
    parked_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    ended_how text,
    ended_by text,
    ended_code text,
    ended_note text,
    ended_reference text,
    PRIMARY KEY (consumer_group, topic, kafka_partition, kafka_offset),
    CHECK (ended_how IN ('PROCESSED', 'CLOSED')),
    CHECK ((ended_at IS NULL) = (ended_how IS NULL) AND (ended_at IS NULL) = (ended_by IS NULL) AND (ended_at IS NULL) = (ended_code IS NULL) AND (ended_at IS NULL) = (ended_note IS NULL))
);

CREATE INDEX kafka_parked_record_open ON kafka_parked_record (consumer_group, parked_at) WHERE ended_at IS NULL;
