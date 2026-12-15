# Top-ups of wallet-service

A top-up that `POST /wallet/top-ups` started runs as the saga `top-up` of wallet-service. Its steps wait in `outlast_outbox` and its deadlines in `outlast_deadline` of the database `wallet`. The worker `watch-what-gave-up` reads both, see [../observability.md](../observability.md#metrics-of-wallet-service), and `OutboxMessageWaits`, `DeadlineOverdue` and `DeadlineFailed` fire with `service="wallet-service"`.

## A step waits, `OutboxMessageWaits`

1. Read the oldest steps: `SELECT kind, key, attempts, last_error, published_at FROM outlast_outbox ORDER BY published_at LIMIT 20`. `key` is the request id of the top-up.
2. `last_error` names the service the step calls: membership-service, banking-service or the ledger of money-service. Check that it runs and that its `callers.json` lets wallet-service call the route.
3. The dispatcher `top-up-steps` sends the step again once the service answers. Nothing else is needed.

## A deadline waits or gave up, `DeadlineOverdue` or `DeadlineFailed`

1. Read the deadline: `SELECT id, kind, payload, attempts, last_error, first_due_at, failed_at FROM outlast_deadline WHERE failed_at IS NOT NULL OR due_at < now() - interval '5 minutes'`.
2. Read the state of its top-up: `SELECT state FROM outlast_saga WHERE kind = 'top-up' AND id = $1` with the request id of the payload.
3. Fix what `last_error` names. A deadline that can still run is tried again by the worker `top-up-deadlines`.
4. A deadline that used all its attempts does not run again by itself, and wallet-service has no action for a person to run it again yet, see [../limitations.md](../limitations.md#wallet-service). Settle the top-up with the bank and the ledger by hand, keep the reference, and report the request id.
