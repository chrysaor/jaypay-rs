# Top-ups of wallet-service

A top-up that `POST /money/increase-eda` or `POST /wallet/top-ups` started runs as the saga `top-up` of wallet-service. The gateway sends the top-ups of the customer site there since the handover, see decision [0168](../decisions/0168-the-gateway-sends-the-top-up-routes-to-wallet-service-and-money-service-starts-no-new-top-up.md). Its steps wait in `outlast_outbox` and its deadlines in `outlast_deadline` of the database `wallet`. The worker `watch-what-gave-up` reads both, see [../observability.md](../observability.md#metrics-of-wallet-service), and `OutboxMessageWaits`, `DeadlineOverdue` and `DeadlineFailed` fire with `service="wallet-service"`.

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

`KafkaRecordParked` with `service="wallet-service"` names a record of `jaypay.ledger.entries` that wallet-service did not take: one it cannot read, or one PostgreSQL did not take after 8 tries. The gateway does not route the parked records of wallet-service, so call them on the service, on port 8080 of a pod of wallet-service in a cluster or of its container in Compose, with the header `X-JayPay-Staff` naming you.

1. List them: `GET /wallet/parked-records`. The row names the error.
2. Fix the cause, then `POST /wallet/parked-records/{topic}/{partition}/{offset}/process-again` with `reasonCode`, `reason` and, where there is one, `reference`. A fact taken before moves nothing again.
3. A record that is no fact of the ledger, or one that no top-up waits for, is closed with `POST /wallet/parked-records/{topic}/{partition}/{offset}/close` and the same fields. See [../api-contract.md](../api-contract.md#wallet-service).

## The handover

The release that hands the top-ups over changes three things at once: the gateway sends `POST /money/increase-eda` and `GET /money/top-ups/{membershipId}` to wallet-service, `WALLET_TOP_UPS_OPEN` and `LEDGER_TOP_UPS_OPEN` are `true` in every environment, and money-service refuses a `requestId` it does not know with 409 `TOP_UPS_MOVED`, because `MONEY_TOP_UPS_OPEN` is not set. Nothing is switched by hand. Roll money-service and wallet-service out before the gateway, so that the ledger takes the steps of wallet-service when the first top-up arrives there.

1. Before the rollout, read what money-service still runs: `SELECT count(*) FROM outlast_saga WHERE kind = 'recharge' AND ended_at IS NULL` in the database `money`. These are finished by the workers of money-service, which keep running.
2. After the rollout, follow the copy of the old top-ups in the database `wallet`: `SELECT rounds, copied, running, last_round_at, finished_at FROM old_top_up_copy`. `copied` is the number of top-ups the last round read, `running` how many of them money-service still ran. A round runs every 5 minutes in every instance, and the log line "Copied the top-ups money-service started, and it still starts or runs some, so they are copied again" names both numbers.
3. `finished_at` is set by the first round in which money-service neither starts top-ups nor runs the saga of one, with the log line "money-service runs no top-up any more, and the top-ups it started are copied, so the list of top-ups answers from wallet-service alone". From then on wallet-service asks money-service only for the steps on the ledger.
4. While `last_round_at` stays older than 10 minutes and `finished_at` is empty, read the log line "Could not copy the top-ups money-service started, and tries again" of wallet-service: it names what money-service answered. Check that money-service runs the same release, that its `callers.json` lets wallet-service call `GET /money/old-top-ups`, and that the NetworkPolicy lets wallet-service reach it.
5. While `running` stays above 0, money-service still runs a saga. Read them with the query of step 1, and see [Top-up through the saga](../flow-states.md#top-up-through-the-saga) for what each waits for. A top-up that ended in review ends its saga, so it does not keep the copy open, and it stays a review of money-service, see [../limitations.md](../limitations.md#wallet-service).
6. A customer who gets 503 `OLD_TOP_UP_NOT_CONFIRMED` or `REGISTERED_ACCOUNT_NOT_CONFIRMED` sends the same request again. The first says that money-service did not answer `GET /money/old-top-ups`, the second that banking-service did not answer `GET /banking/account/{membershipId}`. Nothing was charged.
7. A top-up of wallet-service that stays `LedgerRefused` with `TOP_UP_OPENED_ELSEWHERE` right after the gateway changed, for a `requestId` whose saga `recharge` money-service holds, reached both services at once. Both charge the bank under the id `recharge-<requestId>`, which the bank takes once, and the ledger credits the wallet once, by the saga of money-service. Read `SELECT state FROM outlast_saga WHERE kind = 'top-up' AND id = $1` in the database `wallet` and the change of the `requestId` in money-service, check that the bank holds one charge, and report the request id. The list shows the top-up of wallet-service as `PENDING` until then.

## Going back

Going back is a release or a change of the environment, not a switch alone, because the gateway decides which service a customer reaches.

1. Set `MONEY_TOP_UPS_OPEN` to `true` for money-service and remove `moved: wallet` from the three top-up routes of `deploy/charts/gateway/values.yaml`, then run `make gateway-config` and `make network-policy`, and roll money-service out before the gateway.
2. wallet-service finishes the top-ups it started. Leave `WALLET_TOP_UPS_OPEN` and `LEDGER_TOP_UPS_OPEN` as they are until `SELECT count(*) FROM outlast_saga WHERE kind = 'top-up' AND ended_at IS NULL` in the database `wallet` is 0: without `LEDGER_TOP_UPS_OPEN` the ledger refuses their steps.
3. The list of money-service does not show the top-ups wallet-service started. Their results are in `top_up` and `outlast_saga` of the database `wallet` and in the journal under their request ids.
4. A `requestId` wallet-service started and a customer repeats at money-service is refused by the ledger of money-service, which holds it as opened by wallet-service. Answer the customer from the list of step 3.
