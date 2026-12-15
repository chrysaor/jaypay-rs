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

## A step on the ledger whose answer was lost

The saga takes the result of a credit, a hold or a release from the answer of the ledger, or from the fact of its entry on `jaypay.ledger.entries`, whichever comes first, see [../flow-states.md](../flow-states.md#how-wallet-service-reads-the-facts-of-the-ledger). A top-up whose answer was lost moves on once the fact arrives, and the step that still waits in `outlast_outbox` changes nothing when it is answered later.

1. Check that the fact arrived: `SELECT message_id, received_at FROM outlast_inbox WHERE consumer = 'ledger-entries' ORDER BY received_at DESC LIMIT 20`. `message_id` is the id of the event, which money-service keeps in `ledger_fact` with the key of the entry.
2. A top-up that waits for a void is moved only by the answer, because a void posts no entry. Follow the step above.
3. The log line "An entry of the ledger names a top-up with another amount or member, so it moves nothing" names a fact whose amount or member differs from the top-up of its `requestId`. The top-up waits for the answer. Compare the entry in the journal of money-service with the order in `outlast_saga`, and report the request id.

## A record of the facts of the ledger is parked, `KafkaRecordParked`

`KafkaRecordParked` with `service="wallet-service"` names a record of `jaypay.ledger.entries` that wallet-service did not take: one it cannot read, or one PostgreSQL did not take after 8 tries. The gateway does not route the parked records of wallet-service yet, so call them on the service, on port 8080 of a pod of wallet-service in a cluster or of its container in Compose, with the header `X-JayPay-Staff` naming you.

1. List them: `GET /wallet/parked-records`. The row names the error.
2. Fix the cause, then `POST /wallet/parked-records/{topic}/{partition}/{offset}/process-again` with `reasonCode`, `reason` and, where there is one, `reference`. A fact taken before moves nothing again.
3. A record that is no fact of the ledger, or one that no top-up waits for, is closed with `POST /wallet/parked-records/{topic}/{partition}/{offset}/close` and the same fields. See [../api-contract.md](../api-contract.md#wallet-service).
