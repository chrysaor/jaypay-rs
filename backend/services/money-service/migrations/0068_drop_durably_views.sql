SET LOCAL lock_timeout = '5s';

DROP VIEW durably_inbox, durably_outbox, durably_deadline, durably_saga, durably_event RESTRICT;
