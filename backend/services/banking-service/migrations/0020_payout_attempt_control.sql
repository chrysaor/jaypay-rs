SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_attempt
    ADD COLUMN control_incarnation uuid,
    ADD COLUMN control_revision bigint,
    ADD COLUMN obligation_revision bigint;
