SET LOCAL lock_timeout = '5s';

INSERT INTO top_up (request_id, membership_id, amount, requested_at)
SELECT saga.id, saga.state -> 'order' ->> 'member', (saga.state -> 'order' ->> 'amount')::bigint, saga.started_at
FROM outlast_saga saga
WHERE saga.kind = 'top-up' AND NOT EXISTS (SELECT 1 FROM top_up WHERE request_id = saga.id)
ON CONFLICT (request_id) DO NOTHING;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM outlast_saga saga
        LEFT JOIN top_up ON top_up.request_id = saga.id
        WHERE saga.kind = 'top-up' AND (
            top_up.request_id IS NULL OR top_up.copied_status IS NOT NULL
            OR saga.id IS DISTINCT FROM (saga.state -> 'order' ->> 'request_id')
            OR top_up.membership_id IS DISTINCT FROM (saga.state -> 'order' ->> 'member')
            OR top_up.amount IS DISTINCT FROM (saga.state -> 'order' ->> 'amount')::bigint
        )
    ) THEN
        RAISE EXCEPTION 'The top-up history does not agree with the wallet sagas';
    END IF;
END
$$;
